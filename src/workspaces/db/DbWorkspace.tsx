import "@ant-design/v5-patch-for-react-19";
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { ConfigProvider, Button, message, theme as antdTheme } from "antd";
import zhCN from "antd/locale/zh_CN";
import {
  DiffOutlined,
  SyncOutlined,
  SwapOutlined,
  PlusOutlined,
  SearchOutlined,
} from "@ant-design/icons";
import { useShallow } from "zustand/react/shallow";
import { DeferredFeature } from "./components/common/DeferredFeatureBoundary";
import { ConnectionList } from "./components/connection/ConnectionList";
import { ConnectionForm } from "./components/connection/ConnectionForm";
import { DatabaseTree } from "./components/database/DatabaseTree";
import { DatabaseOverview } from "./components/database/DatabaseOverview";
import { TableContent } from "./components/table/TableContent";
import { TableTabsBar } from "./components/table/TableTabsBar";
import { SqlEditor } from "./components/sql/SqlEditorLazy";
import { ErrorBoundary } from "./components/common/ErrorBoundary";
import { GlobalLoadingBar } from "./components/common/GlobalLoadingBar";
import { ProjectIntroTrigger } from "./components/common/ProjectIntroTrigger";
import { IdleTimeoutSetting } from "./components/common/IdleTimeoutSetting";
import { CommandPalette } from "./components/common/CommandPalette";
import { AppTitlebar } from "./components/layout/AppTitlebar";
import {
  AppIconRail,
  type SidebarPanelMode,
} from "./components/layout/AppIconRail";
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

const loadProjectIntro = () =>
  import("./components/common/ProjectIntroModal").then((module) => ({
    default: module.ProjectIntroModal,
  }));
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

export interface DbWorkspaceHandle {
  openConnections: () => void;
  openNewConnection: () => void;
  openConnection: (connectionId: string) => void;
  toggleSidebar: () => void;
  refreshTerminalSshHosts: () => void;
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
      <Button icon={<SearchOutlined />} onClick={onOpenPalette}>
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
    clearError,
    loadSavedConnections,
    showNewConnectionForm,
  } = useConnectionStore(
    useShallow((s) => ({
      activeConnection: s.activeConnection,
      savedConnections: s.savedConnections,
      showConnectionForm: s.showConnectionForm,
      loading: s.loading,
      error: s.error,
      clearError: s.clearError,
      loadSavedConnections: s.loadSavedConnections,
      showNewConnectionForm: s.showNewConnectionForm,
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

  const [messageApi, contextHolder] = message.useMessage();
  const [introVisible, setIntroVisible] = useState(false);
  const [compareVisible, setCompareVisible] = useState(false);
  const [dataTaskKind, setDataTaskKind] = useState<"row_sync" | "transfer">(
    "row_sync"
  );
  const [dataTaskVisible, setDataTaskVisible] = useState(false);
  const [paletteVisible, setPaletteVisible] = useState(false);

  useGlobalErrorHandler(messageApi);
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

  useIdleDisconnect((msg) => messageApi.info(msg));
  useConnectionRecovery((msg) => messageApi.warning(msg));

  useEffect(() => {
    void loadSavedConnections();
  }, [loadSavedConnections]);

  // 同步已保存数据库连接列表给 Connect Studio 宿主（更新 #dbBadge 与全局 ⌘K）
  useEffect(() => {
    onConnectionsChange?.(savedConnections);
  }, [savedConnections, onConnectionsChange]);

  useEffect(() => {
    if (!error) return;
    messageApi.error({
      content: (
        <div
          style={{
            display: "inline-block",
            verticalAlign: "top",
            textAlign: "left",
            whiteSpace: "pre-wrap",
            overflowWrap: "anywhere",
            maxWidth: "min(720px, calc(100vw - 80px))",
            maxHeight: "min(360px, 50vh)",
            overflowY: "auto",
          }}
        >
          {error}
        </div>
      ),
      duration: 8,
    });
    if (isConnectionLostError(error)) {
      const { activeConnId, forceCleanupConnection } =
        useConnectionStore.getState();
      if (activeConnId) {
        void forceCleanupConnection(activeConnId);
      }
    }
    clearError();
  }, [error, messageApi, clearError]);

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
      <div className="app-shell">
        {contextHolder}
        <GlobalLoadingBar loading={isGlobalLoading} />

        <AppTitlebar
          onOpenPalette={() => setPaletteVisible(true)}
          onOpenShortcuts={() => setShortcutsVisible(true)}
          onShowConnections={() => setSidebarMode("connections")}
          onShowExplorer={() => setSidebarMode("explorer")}
        />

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
          active={introVisible}
          loader={loadProjectIntro}
          onClose={() => setIntroVisible(false)}
          modal
        >
          {(Feature) => (
            <Feature
              open={introVisible}
              onClose={() => setIntroVisible(false)}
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

        <div className="app-body">
          <AppIconRail
            sidebarMode={sidebarMode}
            onSelectExplorer={() => setSidebarMode("explorer")}
            onSelectConnections={() => setSidebarMode("connections")}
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
          />

          {!sidebarCollapsed && (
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
              <div style={{ flex: 1, overflow: "hidden", minWidth: 0 }}>
                {showDatabaseTree ? <DatabaseTree /> : <ConnectionList />}
              </div>
              <div
                className="app-sider-resize-handle"
                onMouseDown={handleResizeStart}
                title="拖拽调整宽度"
              />
            </div>
          )}

          <main className="app-workspace">
            {showConnectionForm ? (
              <div className="connection-form-page">
                <ConnectionForm />
              </div>
            ) : activeConnection ? (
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
            ) : (
              <div className="welcome-empty">
                <div className="welcome-logo">
                  <BrandLogoSvg />
                </div>
                <h1 className="welcome-title">数据库工作台</h1>
                <p className="welcome-subtitle">
                  选择左侧已保存的连接快速接入，或新建 MySQL、PostgreSQL、SQLite、SQL
                  Server、ClickHouse 连接
                </p>
                <Button
                  type="primary"
                  icon={<PlusOutlined />}
                  onClick={showNewConnectionForm}
                >
                  新建连接
                </Button>
                <div className="welcome-shortcuts">
                  <span>
                    <span className="shortcut-key">{modLabel}</span> +{" "}
                    <span className="shortcut-key">K</span> 命令面板
                  </span>
                  <span>
                    <span className="shortcut-key">{modLabel}</span> +{" "}
                    <span className="shortcut-key">N</span> 新建连接
                  </span>
                  <span>
                    <span className="shortcut-key">{modLabel}</span> +{" "}
                    <span className="shortcut-key">/</span> 查看全部快捷键
                  </span>
                </div>
              </div>
            )}
          </main>
        </div>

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
              type="text"
              size="small"
              icon={<DiffOutlined />}
              aria-label="数据库对比"
              onClick={() => setCompareVisible(true)}
            >
              数据库对比
            </Button>
            <Button
              type="text"
              size="small"
              icon={<SyncOutlined />}
              aria-label="数据同步"
              onClick={() => {
                setDataTaskKind("row_sync");
                setDataTaskVisible(true);
              }}
            >
              数据同步
            </Button>
            <Button
              type="text"
              size="small"
              icon={<SwapOutlined />}
              aria-label="数据传输"
              onClick={() => {
                setDataTaskKind("transfer");
                setDataTaskVisible(true);
              }}
            >
              数据传输
            </Button>
            <span className="app-sb-div" />
            <IdleTimeoutSetting />
            <ProjectIntroTrigger onOpen={() => setIntroVisible(true)} />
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

    // 同步宿主主题至内部 themeStore 与 AntD ConfigProvider
    useEffect(() => {
      syncFromHost(theme);
    }, [theme, syncFromHost]);

    // 注册反向回调：DB 内部按 Cmd/Ctrl+L 切换主题时同步通知宿主壳
    useEffect(() => {
      registerHostThemeSync(onThemeChange ?? null);
      return () => registerHostThemeSync(null);
    }, [onThemeChange]);

    const openConnectionById = useCallback(
      (connectionId: string) => {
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
        const saved = store.savedConnections.find((c) => c.id === connectionId);
        if (saved) {
          store.hideConnectionForm();
          setSidebarMode("explorer");
          void store.connect(saved);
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
          openConnectionById(connectionId);
        },
        toggleSidebar() {
          setSidebarCollapsed((prev) => !prev);
        },
        refreshTerminalSshHosts() {
          setTerminalSshRefreshSeq((seq) => seq + 1);
        },
      }),
      [openConnectionById]
    );

    const isDark = theme === "dark";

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
        <ConfigProvider
          locale={zhCN}
          theme={{
            algorithm: isDark
              ? antdTheme.darkAlgorithm
              : antdTheme.defaultAlgorithm,
            token: {
              colorPrimary: isDark ? "#7C89FF" : "#4B5BF5",
              colorPrimaryHover: isDark ? "#929DFF" : "#3C4CE6",
              colorSuccess: isDark ? "#3DD68C" : "#12A150",
              colorWarning: isDark ? "#E9A84C" : "#C2751A",
              colorInfo: isDark ? "#4CC3E0" : "#0E7490",
              colorBgLayout: isDark ? "#0B0E14" : "#EEF0F4",
              colorBgContainer: isDark ? "#141821" : "#FFFFFF",
              colorBgElevated: isDark ? "#1B212E" : "#FFFFFF",
              colorFillAlter: isDark ? "#171C26" : "#F7F8FA",
              colorFillTertiary: isDark ? "#1E2431" : "#F1F3F6",
              colorBorder: isDark ? "#252B38" : "#E4E7EC",
              colorBorderSecondary: isDark ? "#252B38" : "#E4E7EC",
              colorText: isDark ? "#ECEFF5" : "#10141C",
              colorTextSecondary: isDark ? "#A9B1C2" : "#4A5263",
              colorTextTertiary: isDark ? "#7A8496" : "#7C8598",
              controlItemBgActive: isDark ? "#1D2243" : "#EEF0FF",
              controlItemBgActiveHover: isDark ? "#262D57" : "#E3E7FF",
              controlItemBgHover: isDark ? "#1E2431" : "#F1F3F6",
              borderRadius: 6,
              borderRadiusLG: 8,
              borderRadiusSM: 5,
              fontSize: 13,
              fontFamily:
                '"Inter", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", -apple-system, BlinkMacSystemFont, system-ui, sans-serif',
              fontFamilyCode:
                '"JetBrains Mono", "SF Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, monospace',
            },
            components: {
              Table: {
                headerBg: isDark ? "#171C26" : "#F7F8FA",
                headerColor: isDark ? "#7A8496" : "#7C8598",
                borderColor: isDark ? "#252B38" : "#E4E7EC",
                rowHoverBg: isDark ? "#171C26" : "#F7F8FA",
                headerBorderRadius: 0,
                cellPaddingBlockSM: 8,
                cellPaddingInlineSM: 12,
              },
              Tabs: {
                cardBg: isDark ? "#171C26" : "#F7F8FA",
                itemColor: isDark ? "#A9B1C2" : "#4A5263",
                itemSelectedColor: isDark ? "#ECEFF5" : "#10141C",
                itemHoverColor: isDark ? "#ECEFF5" : "#10141C",
                inkBarColor: isDark ? "#7C89FF" : "#4B5BF5",
              },
              Tree: {
                nodeHoverBg: isDark ? "#1E2431" : "#F1F3F6",
                nodeSelectedBg: isDark ? "#1D2243" : "#EEF0FF",
                directoryNodeSelectedBg: isDark ? "#1D2243" : "#EEF0FF",
                titleHeight: 28,
              },
              Modal: {
                contentBg: isDark ? "#141821" : "#FFFFFF",
                headerBg: isDark ? "#141821" : "#FFFFFF",
              },
              Drawer: {
                colorBgElevated: isDark ? "#171C26" : "#F7F8FA",
              },
              Card: {
                colorBgContainer: isDark ? "#141821" : "#FFFFFF",
              },
            },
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
        </ConfigProvider>
      </DbWorkspaceContext.Provider>
    );
  }
);
