import { useMemo } from "react";
import {
  ArrowLeftRight,
  ChevronDown,
  CircleHelp,
  Plug,
  Plus,
  Search,
  Unplug,
} from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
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

  const activeList = Object.entries(activeConnections);
  const activeConfigIds = new Set(
    activeList.map(([, conn]) => conn.config.id).filter(Boolean)
  );
  const quickConnections = savedConnections
    .filter((cfg) => !cfg.id || !activeConfigIds.has(cfg.id))
    .slice(0, 8);
  const sqlHint = !activeConnection
    ? "连接数据库后打开 SQL 编辑器"
    : sqlEditor
      ? "SQL 编辑器"
      : "当前数据库类型暂不支持 SQL 编辑器";

  return (
    <header className="app-titlebar">
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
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
            <ChevronDown
              size={10}
              color="var(--text-3)"
              className="shrink-0"
              aria-hidden
            />
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="start"
          aria-label="切换连接"
          className="max-h-[var(--radix-dropdown-menu-content-available-height)] min-w-[max(200px,var(--radix-dropdown-menu-trigger-width))] max-w-[380px] overflow-y-auto"
        >
          {activeList.length > 0 && (
            <DropdownMenuGroup aria-label="已建立连接">
              <DropdownMenuLabel className="font-normal text-muted-foreground">
                已建立连接
              </DropdownMenuLabel>
              {activeList.map(([connId, conn]) => {
                const current = connId === activeConnId;
                return (
                  <DropdownMenuItem
                    key={connId}
                    onSelect={() => {
                      switchActive(connId);
                      hideConnectionForm();
                      onShowExplorer();
                    }}
                  >
                    <ArrowLeftRight />
                    <span
                      className={cn(
                        "min-w-0 flex-1 truncate",
                        current && "font-semibold"
                      )}
                    >
                      {conn.config.name}
                    </span>
                    {current && (
                      <span className="shrink-0 text-[11px] text-success">
                        当前
                      </span>
                    )}
                  </DropdownMenuItem>
                );
              })}
            </DropdownMenuGroup>
          )}
          {quickConnections.length > 0 && (
            <DropdownMenuGroup aria-label="快速连接">
              <DropdownMenuLabel className="font-normal text-muted-foreground">
                快速连接
              </DropdownMenuLabel>
              {quickConnections.map((cfg, index) => (
                <DropdownMenuItem
                  key={cfg.id ?? index}
                  onSelect={() => {
                    hideConnectionForm();
                    void connect(cfg);
                  }}
                >
                  <Plug />
                  <span className="min-w-0 truncate">{cfg.name}</span>
                </DropdownMenuItem>
              ))}
            </DropdownMenuGroup>
          )}
          {(activeList.length > 0 || quickConnections.length > 0) && (
            <DropdownMenuSeparator />
          )}
          <DropdownMenuItem onSelect={onShowConnections}>
            <Plug />
            管理所有连接
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={showNewConnectionForm}>
            <Plus />
            新建连接
          </DropdownMenuItem>
          {activeConnection && (
            <>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                className="text-destructive focus:bg-destructive-soft focus:text-destructive"
                onSelect={() => void disconnect(activeConnection.connId)}
              >
                <Unplug />
                断开当前连接
              </DropdownMenuItem>
            </>
          )}
        </DropdownMenuContent>
      </DropdownMenu>

      {/* 禁用的按钮不响应悬停，提示放在外层 */}
      <span className="app-sql-action" title={sqlHint}>
        <button
          type="button"
          className="app-sql-btn"
          aria-label="SQL 编辑器"
          disabled={!activeConnection || !sqlEditor}
          onClick={handleOpenSqlEditor}
        >
          <Plus size="1em" aria-hidden />
          新建 SQL
        </button>
      </span>

      <button
        type="button"
        className="app-cmdk-trigger"
        onClick={onOpenPalette}
        aria-label="打开命令面板"
      >
        <Search size={13} className="shrink-0" aria-hidden />
        <span className="app-cmdk-trigger-text">
          搜索表、视图、数据库，或直接运行 SQL
        </span>
        <span className="app-cmdk-kbd">{isMac ? "⌘K" : "Ctrl K"}</span>
      </button>

      <div className="app-titlebar-right">
        <button
          type="button"
          className="app-icon-btn"
          title={`键盘快捷键 (${isMac ? "⌘/" : "Ctrl+/"})`}
          onClick={onOpenShortcuts}
          aria-label="快捷键"
        >
          <CircleHelp size={15} aria-hidden />
        </button>
      </div>
    </header>
  );
}
