import type { BackupMode } from "../../ipc/bindings";
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { ArrowLeftRight, FileDiff, RefreshCw, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Toaster } from "@/components/ui/toaster";
import { useShallow } from "zustand/react/shallow";
import { DeferredFeature } from "./components/common/DeferredFeatureBoundary";
import { ConnectionList } from "./components/connection/ConnectionList";
import { ConnectionForm } from "./components/connection/ConnectionForm";
import { DbConnectionHub } from "./components/connection/DbConnectionHub";
import { DatabaseTree } from "./components/database/DatabaseTree";
import { DatabaseOverview } from "./components/database/DatabaseOverview";
import { TableContent } from "./components/table/TableContent";
import { TableTabsBar } from "./components/table/TableTabsBar";
import { SqlEditor } from "./components/sql/SqlEditorLazy";
import { ErrorBoundary } from "./components/common/ErrorBoundary";
import { GlobalLoadingBar } from "./components/common/GlobalLoadingBar";
import { IdleTimeoutSetting } from "./components/common/IdleTimeoutSetting";
import { CommandPalette } from "./components/common/CommandPalette";
import { AppTitlebar } from "./components/layout/AppTitlebar";
import { useSidebarResize } from "./hooks/useSidebarResize";
import { useIdleDisconnect } from "./hooks/useIdleDisconnect";
import { useKeyboardShortcuts } from "./hooks/useKeyboardShortcuts";
import { useGlobalErrorHandler } from "./hooks/useGlobalErrorHandler";
import { useConnectionRecovery } from "./hooks/useConnectionRecovery";
import { useConnectionStore } from "./stores/connectionStore";
import { useDatabaseStore } from "./stores/databaseStore";
import {
  registerHostThemeSync,
  useThemeStore,
  type ThemeMode,
} from "./stores/themeStore";
import {
  useSettingsStore,
  SIDEBAR_WIDTH_MIN,
  SIDEBAR_WIDTH_MAX,
} from "./stores/settingsStore";
import type { ConnectionConfig } from "./types";
import { isConnectionLostError } from "./utils/connectionErrors";
import { setActiveViewBreadcrumb } from "./utils/crashBreadcrumbs";
import {
  DbWorkspaceContext,
  useDbWorkspaceActive,
} from "./workspaceContext";
import "./styles/db-workspace.css";
import { DB_TOASTER_ID, toast } from "./utils/toast";

const loadShortcutsHelp = () =>
  import("./components/common/ShortcutsHelpModal").then((module) => ({
    default: module.ShortcutsHelpModal,
  }));
const loadDatabaseCompare = () =>
  import("./components/databaseCompare/DatabaseCompareModal").then(
    (module) => ({ default: module.DatabaseCompareModal })
  );
const loadDataTaskPanel = () =>
  import("./components/dataTasks/DataTaskPanel").then((module) => ({
    default: module.DataTaskPanel,
  }));

const isMac =
  typeof navigator !== "undefined" && navigator.platform.includes("Mac");
const modLabel = isMac ? "⌘" : "Ctrl";

/** 状态栏只有 30px 高，操作按钮用比共享紧凑档更小的尺寸。 */
const STATUS_ACTION_CLASS =
  "h-[22px] gap-2 rounded-[5px] px-2 text-[11.5px] font-normal text-muted-foreground hover:bg-surface-muted [&_svg]:size-3";

/** 超过这个字数的报错 8 秒内通常读不完，改为停留到手动关闭。 */
const LONG_ERROR_LENGTH = 80;

type SidebarPanelMode = "explorer" | "connections";

export interface DbWorkspaceHandle {
  openConnections: () => void;
  openNewConnection: () => void;
  openConnection: (connectionId: string) => void;
  toggleSidebar: () => void;
  refreshTerminalSshHosts: () => void;
  reload: (mode?: BackupMode) => Promise<void>;
}

export interface DbWorkspaceProps {
  active: boolean;
  theme: ThemeMode;
  onThemeChange?: (theme: ThemeMode) => void;
  onOpenTerminalSsh?: () => void;
  onConnectionsChange?: (connections: ConnectionConfig[]) => void;
}

function BrandLogoSvg() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.1"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      <ellipse cx="12" cy="6" rx="7.5" ry="3" />
      <path d="M4.5 6v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3V6" />
      <path d="M4.5 12v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3v-6" />
    </svg>
  );
}

function ConnectedEmptyState({
  connectionName,
  host,
  port,
  onOpenPalette,
}: {
  connectionName: string;
  host: string;
  port: number;
  onOpenPalette: () => void;
}) {
  return (
    <div className="welcome-empty">
      <div className="welcome-logo">
        <BrandLogoSvg />
      </div>
      <h2 className="welcome-title">已连接到 {connectionName}</h2>
      {host && (
        <div className="welcome-meta-pill">
          <span className="app-status-dot" />
          <span>
            {host}
            {port ? `:${port}` : ""}
          </span>
        </div>
      )}
      <p className="welcome-subtitle">
        点击左侧对象树中的数据库浏览表与视图，或按下快捷键快速搜索对象与执行 SQL
      </p>
      <Button
        variant="outline"
        className="text-foreground"
        onClick={onOpenPalette}
      >
        <Search />
        快速搜索对象 ({modLabel}K)
      </Button>
    </div>
  );
}

interface DbWorkspaceInnerProps {
  onConnectionsChange?: (connections: ConnectionConfig[]) => void;
  sidebarCollapsed: boolean;
  sidebarMode: SidebarPanelMode;
  setSidebarMode: (mode: SidebarPanelMode) => void;
}

function DbWorkspaceInner({
  onConnectionsChange,
  sidebarCollapsed,
  sidebarMode,
  setSidebarMode,
}: DbWorkspaceInnerProps) {
  const workspaceActive = useDbWorkspaceActive();
  const rootRef = useRef<HTMLDivElement | null>(null);

  const {
    activeConnection,
    savedConnections,
    showConnectionForm,
    loading: connectionLoading,
    error,
    errorConnId,
    clearError,
    loadSavedConnections,
  } = useConnectionStore(
    useShallow((s) => ({
      activeConnection: s.activeConnection,
      savedConnections: s.savedConnections,
      showConnectionForm: s.showConnectionForm,
      loading: s.loading,
      error: s.error,
      errorConnId: s.errorConnId,
      clearError: s.clearError,
      loadSavedConnections: s.loadSavedConnections,
    }))
  );

  const {
    selectedDatabase,
    selectedTable,
    openTabs,
    activeTabIndex,
    viewMode,
    treeLoading,
    structureLoading,
    tableContentActiveTab,
  } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
      openTabs: s.openTabs,
      activeTabIndex: s.activeTabIndex,
      viewMode: s.viewMode,
      treeLoading: s.treeLoading,
      structureLoading: s.structureLoading,
      tableContentActiveTab: s.tableContentActiveTab,
    }))
  );

  const sidebarWidth = useSettingsStore((s) => s.sidebarWidth);
  const setSidebarWidth = useSettingsStore((s) => s.setSidebarWidth);
  const { siderRef, onMouseDown: handleResizeStart } = useSidebarResize({
    width: sidebarWidth,
    minWidth: SIDEBAR_WIDTH_MIN,
    maxWidth: SIDEBAR_WIDTH_MAX,
    onCommit: setSidebarWidth,
  });

  const [compareVisible, setCompareVisible] = useState(false);
  const [dataTaskKind, setDataTaskKind] = useState<"row_sync" | "transfer">(
    "row_sync"
  );
  const [dataTaskVisible, setDataTaskVisible] = useState(false);
  const [paletteVisible, setPaletteVisible] = useState(false);

  useGlobalErrorHandler();
  const { shortcutsVisible, setShortcutsVisible } = useKeyboardShortcuts();

  // 容器级禁用 macOS WebKit 自动大写/纠错，不污染其他工作台
  useEffect(() => {
    const container = rootRef.current;
    if (!container || typeof MutationObserver === "undefined") return;
    const applyAttrs = (root: HTMLElement) => {
      const targets =
        root.tagName === "INPUT" || root.tagName === "TEXTAREA"
          ? [root]
          : Array.from(root.querySelectorAll<HTMLElement>("input, textarea"));
      for (const el of targets) {
        el.setAttribute("autocapitalize", "off");
        el.setAttribute("autocorrect", "off");
        el.setAttribute("spellcheck", "false");
      }
    };
    applyAttrs(container);
    const observer = new MutationObserver((mutations) => {
      for (const m of mutations) {
        for (const node of m.addedNodes) {
          if (node instanceof HTMLElement) {
            applyAttrs(node);
          }
        }
      }
    });
    observer.observe(container, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, []);

  // ⌘K / Ctrl+K 打开数据库对象命令面板（仅数据库工作台激活时生效）
  useEffect(() => {
    if (!workspaceActive) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteVisible((prev) => !prev);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [workspaceActive]);

  // 建立连接后自动切回对象浏览器
  useEffect(() => {
    if (activeConnection && !showConnectionForm) {
      setSidebarMode("explorer");
    }
  }, [activeConnection, showConnectionForm, setSidebarMode]);

  useIdleDisconnect((msg) => toast.info(msg));
  useConnectionRecovery((msg) => toast.warning(msg));

  useEffect(() => {
    void loadSavedConnections();
  }, [loadSavedConnections]);

  // 同步已保存数据库连接列表给 Connect Studio 宿主（更新顶栏数量与全局搜索）
  useEffect(() => {
    onConnectionsChange?.(savedConnections);
  }, [savedConnections, onConnectionsChange]);

  // 再次连接或打开连接表单时，关闭之前停留的长报错，避免过时或挡住表单；
  // 连接在开始时就关闭，不会误关并行连接稍后弹出的报错。
  const longErrorIds = useRef(new Set<string>());
  useEffect(
    () =>
      useConnectionStore.subscribe((state, previous) => {
        const connecting = state.connectAttempt !== previous.connectAttempt;
        // 表单已打开时也可能换成新建或另一个连接，此时只有编辑对象会变。
        const formOpened =
          state.showConnectionForm &&
          (!previous.showConnectionForm ||
            state.editingConnection !== previous.editingConnection);
        if (!connecting && !formOpened) return;
        longErrorIds.current.forEach(toast.dismiss);
        longErrorIds.current.clear();
      }),
    []
  );

  useEffect(() => {
    if (!error) return;
    // 每次连接使用新的 id：旧提示退场期间，相同内容的新提示不能被一起移除。
    const longErrorId =
      error.length > LONG_ERROR_LENGTH
        ? `${useConnectionStore.getState().connectAttempt}:${error}`
        : null;
    if (longErrorId) longErrorIds.current.add(longErrorId);
    toast.error(
      <div className="max-h-[min(360px,50vh)] overflow-y-auto whitespace-pre-wrap [overflow-wrap:anywhere]">
        {error}
      </div>,
      longErrorId
        ? { id: longErrorId, duration: Infinity, closeButton: true }
        : { duration: 8000 }
    );
    // 新建连接被拒绝等错误不属于任何活动连接，不能据此清理正在使用的连接。
    if (errorConnId && isConnectionLostError(error)) {
      void useConnectionStore.getState().forceCleanupConnection(errorConnId);
    }
    clearError();
  }, [error, errorConnId, clearError]);

  useEffect(() => {
    if (showConnectionForm) {
      setActiveViewBreadcrumb("connection-form");
      return;
    }
    if (!activeConnection) {
      setActiveViewBreadcrumb("connection-list");
      return;
    }
    const activeTab = openTabs[activeTabIndex];
    if (viewMode === "overview" && selectedDatabase) {
      setActiveViewBreadcrumb("database-overview", {
        connection: activeConnection.config.name,
        database: selectedDatabase,
        source: activeTab?.type === "sql" ? "sql-tab" : undefined,
      });
      return;
    }
    if (activeTab?.type === "sql") {
      setActiveViewBreadcrumb("sql-tab", {
        connection: activeConnection.config.name,
        database: selectedDatabase,
        tab_id: activeTab.id,
      });
      return;
    }
    if (activeTab?.type === "table") {
      setActiveViewBreadcrumb("table-content", {
        connection: activeConnection.config.name,
        database: activeTab.database,
        table: activeTab.table,
        tab: tableContentActiveTab,
      });
      return;
    }
    if (selectedDatabase) {
      setActiveViewBreadcrumb("database-overview", {
        connection: activeConnection.config.name,
        database: selectedDatabase,
      });
      return;
    }
    setActiveViewBreadcrumb("connection-home", {
      connection: activeConnection.config.name,
    });
  }, [
    activeConnection,
    activeTabIndex,
    openTabs,
    selectedDatabase,
    selectedTable,
    showConnectionForm,
    viewMode,
    tableContentActiveTab,
  ]);

  const isGlobalLoading = connectionLoading || treeLoading || structureLoading;
  const showDatabaseTree =
    Boolean(activeConnection) &&
    !showConnectionForm &&
    sidebarMode === "explorer";

  return (
    <div
      ref={rootRef}
      className="db-workspace-root"
      onContextMenu={(e) => e.preventDefault()}
    >
      <GlobalLoadingBar loading={isGlobalLoading} />

      <CommandPalette
        open={paletteVisible}
        onClose={() => setPaletteVisible(false)}
        onOpenCompare={() => setCompareVisible(true)}
        onOpenDataSync={() => {
          setDataTaskKind("row_sync");
          setDataTaskVisible(true);
        }}
        onOpenDataTransfer={() => {
          setDataTaskKind("transfer");
          setDataTaskVisible(true);
        }}
        onOpenShortcuts={() => setShortcutsVisible(true)}
        onSelectExplorer={() => setSidebarMode("explorer")}
      />

      <DeferredFeature
        active={shortcutsVisible}
        loader={loadShortcutsHelp}
        onClose={() => setShortcutsVisible(false)}
        modal
      >
        {(Feature) => (
          <Feature
            open={shortcutsVisible}
            onClose={() => setShortcutsVisible(false)}
          />
        )}
      </DeferredFeature>
      <DeferredFeature
        active={compareVisible}
        loader={loadDatabaseCompare}
        onClose={() => setCompareVisible(false)}
        modal
      >
        {(Feature) => (
          <Feature
            open={compareVisible}
            onClose={() => setCompareVisible(false)}
          />
        )}
      </DeferredFeature>
      <DeferredFeature
        active={dataTaskVisible}
        loader={loadDataTaskPanel}
        onClose={() => setDataTaskVisible(false)}
        modal
      >
        {(Feature) => (
          <Feature
            open={dataTaskVisible}
            kind={dataTaskKind}
            onClose={() => setDataTaskVisible(false)}
          />
        )}
      </DeferredFeature>

      {!sidebarCollapsed && (
        <>
          <div
            ref={siderRef}
            className="app-resizable-sider"
            style={{
              flex: `0 0 ${sidebarWidth}px`,
              width: sidebarWidth,
              minWidth: SIDEBAR_WIDTH_MIN,
              maxWidth: SIDEBAR_WIDTH_MAX,
            }}
          >
            <div className="cs-segmented app-sider-tabs" role="group" aria-label="数据库侧栏">
              <button
                type="button"
                className={showDatabaseTree ? "is-on" : undefined}
                aria-label="对象浏览器"
                aria-pressed={showDatabaseTree}
                disabled={!activeConnection}
                onClick={() => {
                  useConnectionStore.getState().hideConnectionForm();
                  setSidebarMode("explorer");
                }}
              >
                对象浏览器
              </button>
              <button
                type="button"
                className={showDatabaseTree ? undefined : "is-on"}
                aria-label="连接管理"
                aria-pressed={!showDatabaseTree}
                onClick={() => setSidebarMode("connections")}
              >
                连接管理
              </button>
            </div>
            <div className="app-sider-content">
              {showDatabaseTree ? <DatabaseTree /> : <ConnectionList />}
            </div>
          </div>
          <div
            className="cs-side-resizer app-sider-resize-handle"
            onMouseDown={handleResizeStart}
            role="separator"
            aria-label="调整侧边栏宽度"
            aria-orientation="vertical"
            title="拖拽调整宽度"
          />
        </>
      )}

      <div className="cs-sheet app-sheet">
        <AppTitlebar
          onOpenPalette={() => setPaletteVisible(true)}
          onOpenShortcuts={() => setShortcutsVisible(true)}
          onShowConnections={() => setSidebarMode("connections")}
          onShowExplorer={() => setSidebarMode("explorer")}
        />

        <main className="app-workspace">
          {showConnectionForm ? (
            <div className="connection-form-page">
              <ConnectionForm />
            </div>
          ) : !activeConnection || sidebarMode === "connections" ? (
            <DbConnectionHub onOpenExplorer={() => setSidebarMode("explorer")} />
          ) : (
            openTabs.length > 0 ? (
              <div
                style={{
                  flex: 1,
                  minHeight: 0,
                  display: "flex",
                  flexDirection: "column",
                }}
              >
                <TableTabsBar />
                {(() => {
                  const activeTab = openTabs[activeTabIndex];
                  if (viewMode === "overview" && selectedDatabase) {
                    return (
                      <div
                        style={{
                          flex: 1,
                          minHeight: 0,
                          display: "flex",
                          flexDirection: "column",
                        }}
                      >
                        <DatabaseOverview />
                      </div>
                    );
                  }
                  if (activeTab?.type === "sql") {
                    return (
                      <div className="sql-editor-pane">
                        <SqlEditor key={activeTab.id} tabId={activeTab.id} />
                      </div>
                    );
                  }
                  if (
                    activeTab?.type === "table" &&
                    selectedDatabase &&
                    selectedTable
                  ) {
                    return (
                      <TableContent
                        key={`${selectedDatabase}|${selectedTable}`}
                      />
                    );
                  }
                  return selectedDatabase ? (
                    <div
                      style={{
                        flex: 1,
                        minHeight: 0,
                        display: "flex",
                        flexDirection: "column",
                      }}
                    >
                      <DatabaseOverview />
                    </div>
                  ) : (
                    <ConnectedEmptyState
                      connectionName={activeConnection.config.name}
                      host={activeConnection.config.host}
                      port={activeConnection.config.port}
                      onOpenPalette={() => setPaletteVisible(true)}
                    />
                  );
                })()}
              </div>
            ) : selectedDatabase ? (
              <div
                style={{
                  flex: 1,
                  minHeight: 0,
                  display: "flex",
                  flexDirection: "column",
                }}
              >
                <DatabaseOverview />
              </div>
            ) : (
              <ConnectedEmptyState
                connectionName={activeConnection.config.name}
                host={activeConnection.config.host}
                port={activeConnection.config.port}
                onOpenPalette={() => setPaletteVisible(true)}
              />
            )
          )}
        </main>

        <footer className="app-statusbar">
          <div className="app-sb-left">
            {activeConnection ? (
              <>
                <span className="app-sb-conn">
                  <span className="app-status-dot" />
                  <span>已连接</span>
                  <strong>
                    {activeConnection.config.host
                      ? `${activeConnection.config.host}:${activeConnection.config.port}`
                      : activeConnection.config.name}
                  </strong>
                  {activeConnection.config.database && (
                    <span>/ {activeConnection.config.database}</span>
                  )}
                </span>
                {selectedDatabase && selectedTable && (
                  <>
                    <span className="app-sb-div" />
                    <span className="app-sb-meta">
                      {selectedDatabase}.{selectedTable}
                    </span>
                  </>
                )}
                {activeConnection.config.ssh && (
                  <>
                    <span className="app-sb-div" />
                    <span className="app-sb-meta">
                      SSH: {activeConnection.config.ssh.host}
                    </span>
                  </>
                )}
              </>
            ) : (
              <span className="app-sb-conn">
                <span className="app-status-dot offline" />
                <span>未连接</span>
              </span>
            )}
          </div>

          <div className="app-sb-right">
            <Button
              variant="ghost"
              size="compact-sm"
              className={STATUS_ACTION_CLASS}
              aria-label="数据库对比"
              onClick={() => setCompareVisible(true)}
            >
              <FileDiff />
              数据库对比
            </Button>
            <Button
              variant="ghost"
              size="compact-sm"
              className={STATUS_ACTION_CLASS}
              aria-label="数据同步"
              onClick={() => {
                setDataTaskKind("row_sync");
                setDataTaskVisible(true);
              }}
            >
              <RefreshCw />
              数据同步
            </Button>
            <Button
              variant="ghost"
              size="compact-sm"
              className={STATUS_ACTION_CLASS}
              aria-label="数据传输"
              onClick={() => {
                setDataTaskKind("transfer");
                setDataTaskVisible(true);
              }}
            >
              <ArrowLeftRight />
              数据传输
            </Button>
            <span className="app-sb-div" />
            <IdleTimeoutSetting />
          </div>
        </footer>
      </div>
    </div>
  );
}

export const DbWorkspace = forwardRef<DbWorkspaceHandle, DbWorkspaceProps>(
  function DbWorkspace(
    { active, theme, onThemeChange, onOpenTerminalSsh, onConnectionsChange },
    ref
  ) {
    const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
    const [sidebarMode, setSidebarMode] =
      useState<SidebarPanelMode>("explorer");
    const [terminalSshRefreshSeq, setTerminalSshRefreshSeq] = useState(0);

    const syncFromHost = useThemeStore((s) => s.syncFromHost);

    // 同步宿主主题至内部 themeStore
    useEffect(() => {
      syncFromHost(theme);
    }, [theme, syncFromHost]);

    // 注册反向回调：DB 内部按 Cmd/Ctrl+L 切换主题时同步通知宿主壳
    useEffect(() => {
      registerHostThemeSync(onThemeChange ?? null);
      return () => registerHostThemeSync(null);
    }, [onThemeChange]);

    const openConnectionById = useCallback(
      async (connectionId: string) => {
        const store = useConnectionStore.getState();
        const existingActive = Object.entries(store.activeConnections).find(
          ([, conn]) => conn.config.id === connectionId
        );
        if (existingActive) {
          store.switchActive(existingActive[0]);
          store.hideConnectionForm();
          setSidebarMode("explorer");
          return;
        }
        const isSaved = () =>
          useConnectionStore
            .getState()
            .savedConnections.some((c) => c.id === connectionId);
        // 工作台刚打开时列表可能还没有读取完成。
        if (!isSaved()) await store.loadSavedConnections();
        if (isSaved()) {
          store.hideConnectionForm();
          setSidebarMode("explorer");
          void store.connect(connectionId);
        } else {
          setSidebarMode("connections");
        }
      },
      []
    );

    useImperativeHandle(
      ref,
      () => ({
        openConnections() {
          useConnectionStore.getState().hideConnectionForm();
          setSidebarCollapsed(false);
          setSidebarMode("connections");
        },
        openNewConnection() {
          setSidebarCollapsed(false);
          useConnectionStore.getState().showNewConnectionForm();
        },
        openConnection(connectionId: string) {
          setSidebarCollapsed(false);
          void openConnectionById(connectionId);
        },
        toggleSidebar() {
          setSidebarCollapsed((prev) => !prev);
        },
        async reload(mode = "merge") {
          const store = useConnectionStore.getState();
          if (mode === "replace") {
            for (const id of Object.keys(store.activeConnections)) {
              await store.forceCleanupConnection(id);
            }
            store.hideConnectionForm();
            setSidebarMode("connections");
          }
          setTerminalSshRefreshSeq((seq) => seq + 1);
          await store.reloadSavedConnectionCatalog();
        },
        refreshTerminalSshHosts() {
          setTerminalSshRefreshSeq((seq) => seq + 1);
        },
      }),
      [openConnectionById]
    );

    return (
      <DbWorkspaceContext.Provider
        value={{
          active,
          theme,
          onThemeChange,
          onOpenTerminalSsh,
          terminalSshRefreshSeq,
        }}
      >
        <ErrorBoundary>
          <DbWorkspaceInner
            onConnectionsChange={onConnectionsChange}
            sidebarCollapsed={sidebarCollapsed}
            sidebarMode={sidebarMode}
            setSidebarMode={setSidebarMode}
          />
        </ErrorBoundary>
        {/*
         * 放在错误边界外，崩溃页的提示才能显示；挂到 body，切到其他工作台后仍能看到断线等通知。
         */}
        {createPortal(
          <Toaster id={DB_TOASTER_ID} theme={theme} />,
          document.body
        )}
      </DbWorkspaceContext.Provider>
    );
  }
);
