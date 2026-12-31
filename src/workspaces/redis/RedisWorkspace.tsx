import type { BackupMode } from "../../ipc/bindings";
import "./styles/redis-workspace.css";
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
} from "react";

import { createPortal } from "react-dom";
import { Toaster } from "@/components/ui/toaster";
import { useSidebarResize } from "../../hooks/useSidebarResize";

import { createLazyPage } from "./components/createLazyPage";
import { REDIS_TOASTER_ID } from "./components/Toast";
import BulkTaskPanel from "./features/tasks/BulkTaskPanel";
import ConnectionPage, { type ConnectionPageHandle } from "./features/connections/ConnectionPage";
import { connectionAddress } from "./features/connections/connectionState";
import ShortcutPalette, { type ShortcutAction } from "./features/shortcuts/ShortcutPalette";
import { terminalSshHostsErrorMessage } from "../../services/terminalSshHosts";
import { getAppSettings, listConnections, listTerminalSshHosts } from "./lib/tauri";
import type {
  AppSettings,
  ConnectionProfile,
  TerminalSshHostSummary,
  Workspace,
} from "./lib/types";
import { DEFAULT_APP_SETTINGS } from "./features/settings/settingsState";
import {
  RedisWorkspaceContext,
  type RedisWorkspaceContextValue,
} from "./workspaceContext";

// 连接管理是首屏，保持静态导入；其余页面在首次打开时加载。
const BrowserPage = createLazyPage(() => import("./features/browser/BrowserPage"), "Browser");
const TopologyPage = createLazyPage(() => import("./features/topology/TopologyPage"), "Cluster 拓扑");
const DatabaseAnalysisPage = createLazyPage(() => import("./features/database-analysis/DatabaseAnalysisPage"), "数据库分析");
const DatabasePage = createLazyPage(() => import("./features/database/DatabasePage"), "Database");
const ObservabilityPage = createLazyPage(() => import("./features/observability/ObservabilityPage"), "运维观察");
const QueryLibraryPage = createLazyPage(() => import("./features/query-library/QueryLibraryPage"), "Query Library");
const SearchPage = createLazyPage(() => import("./features/search/SearchPage"), "Search / Query");
const SettingsPage = createLazyPage(() => import("./features/settings/SettingsPage"), "设置");
const WorkbenchPage = createLazyPage(() => import("./features/workbench/WorkbenchPage"), "Workbench");
const CliPage = createLazyPage(() => import("./features/cli/CliPage"), "CLI");

type AppSection = "connections" | Workspace;

const REDIS_SIDEBAR_STORAGE_KEY = "cs.redis.sidebar-width";
const REDIS_SIDEBAR_DEFAULT_WIDTH = 224;
const REDIS_SIDEBAR_MIN_WIDTH = 180;
const REDIS_SIDEBAR_MAX_WIDTH = 480;

export interface RedisWorkspaceHandle {
  openConnections: () => void;
  openNewConnection: () => void;
  openConnection: (connectionId: string) => void;
  toggleSidebar: () => void;
  refreshTerminalSshHosts: () => void;
  reload: (mode?: BackupMode) => Promise<void>;
}

export interface RedisWorkspaceProps {
  active: boolean;
  theme: "light" | "dark";
  onThemeChange?: (theme: "light" | "dark") => void;
  onOpenTerminalSsh?: () => void;
  onConnectionsChange?: (profiles: ConnectionProfile[]) => void;
}

interface NavigationItem {
  id: AppSection;
  label: string;
  description: string;
  icon:
    | "connections"
    | "browser"
    | "search-query"
    | "workbench"
    | "database"
    | "database-analysis"
    | "observability"
    | "query-library"
    | "settings";
}

const navigationGroups: { label: string; items: NavigationItem[] }[] = [
  {
    label: "核心工作区",
    items: [
      { id: "browser", label: "Browser", description: "键浏览", icon: "browser" },
      {
        id: "search-query",
        label: "Search / Query",
        description: "索引与查询",
        icon: "search-query",
      },
      {
        id: "workbench",
        label: "Workbench",
        description: "命令工作台",
        icon: "workbench",
      },
      { id: "cli", label: "CLI", description: "持久命令会话", icon: "workbench" },
    ],
  },
  {
    label: "实例与工具",
    items: [
      {
        id: "database",
        label: "Database",
        description: "实例概览",
        icon: "database",
      },
      { id: "topology", label: "Cluster 拓扑", description: "节点与槽位", icon: "database" },
      {
        id: "database-analysis",
        label: "数据库分析",
        description: "键空间分析",
        icon: "database-analysis",
      },
      {
        id: "observability",
        label: "运维观察",
        description: "Slow Log / Pub/Sub / Profiler",
        icon: "observability",
      },
      {
        id: "query-library",
        label: "Query Library",
        description: "保存查询",
        icon: "query-library",
      },
      {
        id: "settings",
        label: "设置",
        description: "应用偏好",
        icon: "settings",
      },
    ],
  },
];

const navigationItems: NavigationItem[] = [
  {
    id: "connections",
    label: "连接管理",
    description: "Connections",
    icon: "connections",
  },
  ...navigationGroups.flatMap(({ items }) => items),
];

const navigationShortcuts: Partial<Record<AppSection, ShortcutAction["shortcut"]>> = {
  connections: { key: "1", label: "Ctrl/Cmd+1" },
  browser: { key: "2", label: "Ctrl/Cmd+2" },
  workbench: { key: "3", label: "Ctrl/Cmd+3" },
  "query-library": { key: "4", label: "Ctrl/Cmd+4" },
  settings: { key: ",", label: "Ctrl/Cmd+," },
};

const workspaceInputSelectors: Partial<Record<AppSection, string>> = {
  browser: "button.browser-filter-trigger",
  workbench: "#redis-command-input",
  "search-query": 'input[aria-label="查询语句"]',
  cli: ".cli-page input",
  "query-library": 'input[aria-label="搜索已保存查询"]',
};

function NavigationIcon({ type }: { type: NavigationItem["icon"] }) {
  if (type === "connections") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path d="M8 7V4m8 3V4M5 8h14v3a5 5 0 0 1-5 5h-4a5 5 0 0 1-5-5V8Z" />
        <path d="M8 16v4m8-4v4M8 20h8" />
      </svg>
    );
  }

  if (type === "browser") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <rect x="4" y="4" width="16" height="16" rx="2" />
        <path d="M4 9h16M9 9v11M15 9v11" />
      </svg>
    );
  }

  if (type === "search-query") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <circle cx="10.5" cy="10.5" r="5.5" />
        <path d="m15 15 5 5" />
      </svg>
    );
  }

  if (type === "database" || type === "database-analysis") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <ellipse cx="12" cy="6" rx="7" ry="3" />
        <path d="M5 6v6c0 1.7 3.1 3 7 3s7-1.3 7-3V6M5 12v6c0 1.7 3.1 3 7 3s7-1.3 7-3v-6" />
      </svg>
    );
  }

  if (type === "query-library") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path d="M6 4h12v16H6zM9 8h6M9 12h6M9 16h4" />
      </svg>
    );
  }

  if (type === "observability") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path d="M4 17h3l2.3-6 3.1 9 2.4-7H20" />
        <path d="M4 5h16" />
      </svg>
    );
  }

  if (type === "settings") {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
        <path d="m9.5 4 .7-1h3.6l.7 1 1.2.7 1.2-.2 1.8 1.8-.2 1.2.7 1.2 1 .7v3.6l-1 .7-.7 1.2.2 1.2-1.8 1.8-1.2-.2-1.2.7-.7 1h-3.6l-.7-1-1.2-.7-1.2.2-1.8-1.8.2-1.2-.7-1.2-1-.7V9.4l1-.7.7-1.2-.2-1.2 1.8-1.8 1.2.2L9.5 4Z" />
        <circle cx="12" cy="11.5" r="2.5" />
      </svg>
    );
  }

  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      <path d="m8 8-4 4 4 4M16 8l4 4-4 4M14 5l-4 14" />
    </svg>
  );
}

export const RedisWorkspace = forwardRef<RedisWorkspaceHandle, RedisWorkspaceProps>(
  function RedisWorkspace(
    { active, theme, onThemeChange, onOpenTerminalSsh, onConnectionsChange },
    ref,
  ) {
    const [activeProfile, setActiveProfile] = useState<ConnectionProfile | null>(null);
    const [savedProfiles, setSavedProfiles] = useState<ConnectionProfile[]>([]);
    const [switchingConnections, setSwitchingConnections] = useState<Set<string>>(() => new Set());
    const [connectionWorkspaceOpen, setConnectionWorkspaceOpen] = useState(false);
    const [activeSection, setActiveSection] = useState<AppSection>("connections");
    const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
    const [settings, setSettings] = useState<AppSettings>(() => ({
      ...DEFAULT_APP_SETTINGS,
      theme,
    }));
    const [pendingWorkbenchCommand, setPendingWorkbenchCommand] = useState<string | null>(null);
    const [terminalSshHosts, setTerminalSshHosts] = useState<TerminalSshHostSummary[]>([]);
    const [terminalSshLoading, setTerminalSshLoading] = useState(false);
    const [terminalSshError, setTerminalSshError] = useState<string | null>(null);
    const [newConnToken, setNewConnToken] = useState(0);
    const [openConnRequest, setOpenConnRequest] = useState<{ id: string; token: number } | null>(
      null,
    );
    const root = useRef<HTMLDivElement>(null);
    const appShell = useRef<HTMLElement>(null);
    const workspace = useRef<HTMLElement>(null);
    const connectionPage = useRef<ConnectionPageHandle>(null);
    const pendingNavigationFocus = useRef<AppSection | null>(null);

    const previewSidebarWidth = useCallback((nextWidth: number) => {
      appShell.current?.style.setProperty("--redis-sidebar-width", `${nextWidth}px`);
    }, []);
    const {
      width: sidebarWidth,
      isDragging: sidebarResizing,
      onMouseDown: handleSidebarResizeStart,
      resetWidth: handleSidebarWidthReset,
    } = useSidebarResize({
      storageKey: REDIS_SIDEBAR_STORAGE_KEY,
      defaultWidth: REDIS_SIDEBAR_DEFAULT_WIDTH,
      minWidth: REDIS_SIDEBAR_MIN_WIDTH,
      maxWidth: REDIS_SIDEBAR_MAX_WIDTH,
      disabled: sidebarCollapsed,
      onPreview: previewSidebarWidth,
    });

    const refreshTerminalSshHosts = useCallback(async () => {
      setTerminalSshLoading(true);
      try {
        const hosts = await listTerminalSshHosts();
        setTerminalSshHosts(hosts);
        setTerminalSshError(null);
      } catch (error) {
        setTerminalSshError(terminalSshHostsErrorMessage(error));
      } finally {
        setTerminalSshLoading(false);
      }
    }, []);

    useEffect(() => {
      void refreshTerminalSshHosts();
    }, [refreshTerminalSshHosts]);

    useEffect(() => {
      if (pendingNavigationFocus.current === activeSection) {
        workspace.current
          ?.closest(".redis-workspace-root")
          ?.querySelector<HTMLElement>(`[data-app-section="${activeSection}"]`)
          ?.focus();
      }
      pendingNavigationFocus.current = null;
    }, [activeSection, connectionWorkspaceOpen]);

    useEffect(() => {
      let mounted = true;
      void getAppSettings()
        .then((loaded) => {
          if (mounted) {
            setSettings(loaded);
          }
        })
        .catch(() => undefined);

      return () => {
        mounted = false;
      };
    }, []);

    useEffect(() => {
      setSettings((current) =>
        current.theme === "system" ? current : { ...current, theme },
      );
    }, [theme]);

    const handleOpenConnection = useCallback((profile: ConnectionProfile | null) => {
      setActiveProfile(profile);
      setConnectionWorkspaceOpen(profile !== null);
      if (!profile) setPendingWorkbenchCommand(null);
      setActiveSection(profile ? "browser" : "connections");
    }, []);

    const handleBackToConnections = useCallback(() => {
      pendingNavigationFocus.current = "connections";
      setConnectionWorkspaceOpen(false);
      setPendingWorkbenchCommand(null);
      setActiveSection("connections");
    }, []);

    const handleProfilesChange = useCallback(
      (profiles: ConnectionProfile[]) => {
        setSavedProfiles(profiles);
        onConnectionsChange?.(profiles);
      },
      [onConnectionsChange],
    );

    const handleResumeActiveWorkspace = useCallback(() => {
      if (!activeProfile) return;
      setConnectionWorkspaceOpen(true);
      setActiveSection("browser");
    }, [activeProfile]);

    const handleQuickOpenProfile = useCallback(
      (profile: ConnectionProfile) => {
        if (activeProfile?.id === profile.id) {
          setConnectionWorkspaceOpen(true);
          setActiveSection("browser");
          return;
        }
        setConnectionWorkspaceOpen(false);
        setActiveSection("connections");
        setOpenConnRequest((current) => ({
          id: profile.id,
          token: (current?.token ?? 0) + 1,
        }));
      },
      [activeProfile],
    );

    const handleProfileChanged = useCallback((profile: ConnectionProfile) => {
      setActiveProfile((current) => (current?.id === profile.id ? profile : current));
    }, []);

    const handleDatabaseSwitching = useCallback((connectionId: string, switching: boolean) => {
      setSwitchingConnections((current) => {
        const next = new Set(current);
        if (switching) next.add(connectionId);
        else next.delete(connectionId);
        return next;
      });
    }, []);

    const handleSettingsSaved = useCallback(
      (saved: AppSettings) => {
        setSettings(saved);
        if (saved.theme === "light" || saved.theme === "dark") {
          onThemeChange?.(saved.theme);
        } else {
          const prefersDark =
            typeof window !== "undefined" &&
            window.matchMedia?.("(prefers-color-scheme: dark)").matches;
          onThemeChange?.(prefersDark ? "dark" : "light");
        }
      },
      [onThemeChange],
    );

    useImperativeHandle(
      ref,
      () => ({
        openConnections: () => {
          handleBackToConnections();
        },
        openNewConnection: () => {
          handleBackToConnections();
          setNewConnToken((token) => token + 1);
        },
        openConnection: (connectionId: string) => {
          setConnectionWorkspaceOpen(false);
          setActiveSection("connections");
          setOpenConnRequest((current) => ({
            id: connectionId,
            token: (current?.token ?? 0) + 1,
          }));
        },
        toggleSidebar: () => {
          setSidebarCollapsed((collapsed) => !collapsed);
        },
        async reload(mode = "merge") {
          if (mode === "replace") {
            setActiveProfile(null);
            setSwitchingConnections(new Set());
            setOpenConnRequest(null);
            handleBackToConnections();
          }
          const [profiles] = await Promise.all([listConnections(), refreshTerminalSshHosts()]);
          setSavedProfiles(profiles);
          if (connectionPage.current) {
            connectionPage.current.reloadProfiles(profiles, mode === "replace");
          } else {
            onConnectionsChange?.(profiles);
          }
        },
        refreshTerminalSshHosts: () => {
          void refreshTerminalSshHosts();
        },
      }),
      [handleBackToConnections, onConnectionsChange, refreshTerminalSshHosts],
    );

    const activeNavigation = navigationItems.find((item) => item.id === activeSection);
    const currentSection = activeNavigation ?? navigationItems[0];
    const canAccessWorkspace = connectionWorkspaceOpen && activeProfile !== null;
    const isBrowserWorkspace = canAccessWorkspace && activeSection === "browser";
    const isWorkbenchWorkspace = canAccessWorkspace && activeSection === "workbench";
    const isDatabaseWorkspace = canAccessWorkspace && activeSection === "database";
    const isObservabilityWorkspace = canAccessWorkspace && activeSection === "observability";
    const canAccessLocalResources = (section: AppSection) =>
      section === "connections" || section === "query-library" || section === "settings";
    const showConnectionPage =
      activeSection === "connections" ||
      (!canAccessWorkspace && !canAccessLocalResources(activeSection));
    const navigationUnavailable = (section: AppSection) => {
      if (!canAccessLocalResources(section) && !canAccessWorkspace) {
        return "请先从连接管理打开 Redis 连接";
      }
      if (section === "topology" && !activeProfile?.cluster) return "仅 Cluster 连接可用";
      return undefined;
    };
    const navigateTo = (section: AppSection) => {
      if (navigationUnavailable(section)) return;
      if (section === "connections") {
        handleBackToConnections();
      } else {
        setActiveSection(section);
      }
    };
    const primaryInput = () => {
      const selector = workspaceInputSelectors[activeSection];
      const element = selector
        ? workspace.current?.querySelector<
            HTMLInputElement | HTMLTextAreaElement | HTMLButtonElement
          >(selector)
        : null;
      return element && !element.disabled ? element : null;
    };
    const shortcutActions: ShortcutAction[] = [
      ...navigationItems.map((item) => ({
        id: item.id,
        label: item.label,
        description: item.description,
        shortcut: navigationShortcuts[item.id],
        unavailable: () => navigationUnavailable(item.id),
        run: () => {
          if (navigationUnavailable(item.id)) return;
          pendingNavigationFocus.current = item.id;
          navigateTo(item.id);
          workspace.current
            ?.closest(".redis-workspace-root")
            ?.querySelector<HTMLElement>(`[data-app-section="${item.id}"]`)
            ?.focus();
        },
      })),
      {
        id: "focus-input",
        label: "聚焦当前输入",
        description: "键过滤、查询或命令编辑器",
        shortcut: { key: "f", shift: true, label: "Ctrl/Cmd+Shift+F" },
        unavailable: () =>
          primaryInput() ? undefined : "当前工作区没有可用的查询或命令输入",
        run: () => {
          const input = primaryInput();
          if (input instanceof HTMLButtonElement) {
            input.click();
          } else {
            input?.focus();
          }
        },
      },
    ];

    const contextValue = useMemo<RedisWorkspaceContextValue>(
      () => ({
        active,
        theme,
        terminalSshEnabled: true,
        terminalSshHosts,
        terminalSshLoading,
        terminalSshError,
        refreshTerminalSshHosts,
        onOpenTerminalSsh,
      }),
      [
        active,
        theme,
        terminalSshHosts,
        terminalSshLoading,
        terminalSshError,
        refreshTerminalSshHosts,
        onOpenTerminalSsh,
      ],
    );

    const handleContextMenu = (event: MouseEvent<HTMLDivElement>) => {
      const target = event.target as HTMLElement | null;
      if (
        target?.closest(
          'input, textarea, [contenteditable="true"], pre, code',
        )
      ) {
        return;
      }
      event.preventDefault();
    };

    return (
      <RedisWorkspaceContext.Provider value={contextValue}>
        <div
          ref={root}
          className={`redis-workspace-root ${theme === "dark" ? "theme-dark" : "theme-light"}`}
          data-theme={theme}
          onContextMenu={handleContextMenu}
        >
          <main
            ref={appShell}
            className={`app-shell${
              sidebarCollapsed ? " app-shell-sidebar-collapsed" : ""
            }${sidebarResizing ? " app-shell-sidebar-resizing" : ""}${
              isBrowserWorkspace ? " app-shell-browser" : ""
            }${
              isWorkbenchWorkspace ? " app-shell-workbench" : ""
            }${isDatabaseWorkspace ? " app-shell-database" : ""}${
              isObservabilityWorkspace ? " app-shell-observability" : ""
            }`}
            style={{ "--redis-sidebar-width": `${sidebarWidth}px` } as CSSProperties}
          >
            <aside className="app-sidebar" aria-label="产品侧边栏" inert={sidebarCollapsed}>
              {canAccessWorkspace ? (
                <>
                  <button
                    type="button"
                    className="app-back-button cs-side-pill"
                    aria-label="返回连接管理"
                    title="返回连接管理 (Ctrl/Cmd+1)"
                    onClick={handleBackToConnections}
                  >
                    <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
                      <path d="m12 5-7 7 7 7M5 12h14" />
                    </svg>
                    <span className="app-back-label">返回连接管理</span>
                  </button>

                  <div className="app-sidebar-connection" title={connectionAddress(activeProfile)}>
                    <span>当前连接</span>
                    <strong>{activeProfile.name}</strong>
                  </div>

                  <nav aria-label="主导航" className="app-navigation">
                    {navigationGroups.map(({ label, items }) => (
                      <div key={label} className="app-navigation-group" role="group" aria-label={label}>
                        <p className="app-navigation-label">{label}</p>
                        {items
                          .filter((item) => item.id !== "topology" || activeProfile.cluster)
                          .map((item) => {
                            const isActive = currentSection.id === item.id;
                            return (
                              <button
                                type="button"
                                className={`app-navigation-item cs-side-pill${isActive ? " app-navigation-item-active is-on" : ""}`}
                                key={item.id}
                                data-app-section={item.id}
                                aria-label={item.label}
                                aria-current={isActive ? "page" : undefined}
                                aria-disabled={false}
                                title={item.description}
                                onClick={() => navigateTo(item.id)}
                              >
                                <span className="app-navigation-icon">
                                  <NavigationIcon type={item.icon} />
                                </span>
                                <span className="app-navigation-copy">{item.label}</span>
                              </button>
                            );
                          })}
                      </div>
                    ))}
                  </nav>
                </>
              ) : (
                <nav aria-label="主导航" className="app-navigation">
                  <div className="app-navigation-group" role="group" aria-label="Redis 工作台">
                    <p className="app-navigation-label">Redis 工作台</p>
                    {navigationItems
                      .filter((item) => canAccessLocalResources(item.id))
                      .map((item) => {
                        const isActive = currentSection.id === item.id;
                        return (
                          <button
                            type="button"
                            key={item.id}
                            className={`app-navigation-item cs-side-pill${isActive ? " app-navigation-item-active is-on" : ""}`}
                            data-app-section={item.id}
                            aria-label={item.label}
                            aria-current={isActive ? "page" : undefined}
                            title={item.description}
                            onClick={() => navigateTo(item.id)}
                          >
                            <span className="app-navigation-icon">
                              <NavigationIcon type={item.icon} />
                            </span>
                            <span className="app-navigation-copy">{item.label}</span>
                            {item.id === "connections" && savedProfiles.length > 0 ? (
                              <span className="app-navigation-badge" aria-hidden="true">
                                {savedProfiles.length}
                              </span>
                            ) : null}
                          </button>
                        );
                      })}
                  </div>

                  {activeProfile ? (
                    <div className="app-navigation-group app-sidebar-quick-group" role="group" aria-label="当前连接">
                      <p className="app-navigation-label">当前连接</p>
                      <button
                        type="button"
                        className="app-sidebar-active-card"
                        title={`返回 ${activeProfile.name} 工作区`}
                        aria-label={`返回当前连接 ${activeProfile.name}`}
                        onClick={handleResumeActiveWorkspace}
                      >
                        <span className="app-sidebar-active-top">
                          <span className="app-sidebar-conn-dot is-live" aria-hidden="true" />
                          <strong className="app-sidebar-active-name">{activeProfile.name}</strong>
                        </span>
                        <span className="app-sidebar-active-addr">
                          {connectionAddress(activeProfile)}
                        </span>
                      </button>
                    </div>
                  ) : null}

                  {savedProfiles.length > 0 ? (
                    <div className="app-navigation-group app-sidebar-quick-group" role="group" aria-label="已保存连接">
                      <p className="app-navigation-label">已保存连接</p>
                      {savedProfiles.map((profile) => {
                        const isLive = activeProfile?.id === profile.id;
                        const dotTone = isLive
                          ? "is-live"
                          : profile.cluster
                            ? "is-cluster"
                            : profile.sentinel
                              ? "is-sentinel"
                              : "";
                        return (
                          <button
                            type="button"
                            key={profile.id}
                            className={`app-sidebar-conn-item cs-side-pill${isLive ? " is-live" : ""}`}
                            title={`${profile.name} · ${connectionAddress(profile)}`}
                            aria-label={`打开连接 ${profile.name}`}
                            onClick={() => handleQuickOpenProfile(profile)}
                          >
                            <span className={`app-sidebar-conn-dot ${dotTone}`} aria-hidden="true" />
                            <span className="app-sidebar-conn-name">{profile.name}</span>
                            {profile.cluster ? (
                              <span className="app-sidebar-conn-tag" aria-hidden="true">CL</span>
                            ) : profile.sentinel ? (
                              <span className="app-sidebar-conn-tag" aria-hidden="true">SN</span>
                            ) : null}
                          </button>
                        );
                      })}
                    </div>
                  ) : null}
                </nav>
              )}

              <div className="app-sidebar-actions">
                <ShortcutPalette actions={shortcutActions} dialogContainer={root} />
              </div>

              <div className="app-sidebar-footer">
                <span className="app-status-dot" aria-hidden="true" />
                <span>本地模式</span>
              </div>
            </aside>

            <div
              role="separator"
              aria-orientation="vertical"
              aria-label="拖动调整侧边栏宽度，双击恢复默认宽度"
              aria-valuemin={REDIS_SIDEBAR_MIN_WIDTH}
              aria-valuemax={REDIS_SIDEBAR_MAX_WIDTH}
              aria-valuenow={sidebarWidth}
              aria-hidden={sidebarCollapsed || undefined}
              title="拖动调整宽度，双击恢复默认宽度"
              className={`cs-side-resizer redis-sidebar-resizer${
                sidebarResizing ? " is-dragging" : ""
              }`}
              onMouseDown={handleSidebarResizeStart}
              onDoubleClick={handleSidebarWidthReset}
            />

            <section className="app-main cs-sheet">
              <section
                ref={workspace}
                className={`workspace${canAccessWorkspace ? "" : " workspace-home"}${
                  showConnectionPage ? " workspace-connections" : ""
                }${isBrowserWorkspace ? " workspace-browser" : ""}${
                  isWorkbenchWorkspace ? " workspace-workbench" : ""
                }${isDatabaseWorkspace ? " workspace-database" : ""}${
                  isObservabilityWorkspace ? " workspace-observability" : ""
                }`}
                aria-label={canAccessWorkspace ? "当前工作区" : "本地页面"}
              >
                {showConnectionPage ? (
                  <ConnectionPage
                    ref={connectionPage}
                    activeConnectionId={activeProfile?.id ?? null}
                    onOpenConnection={handleOpenConnection}
                    onProfilesChange={handleProfilesChange}
                    newConnectionRequestToken={newConnToken}
                    openConnectionRequest={openConnRequest}
                  />
                ) : null}
                {canAccessWorkspace && activeProfile ? (
                  <p className="workspace-context" aria-live="polite">
                    {`当前连接：${activeProfile.name} · ${connectionAddress(activeProfile)}`}
                  </p>
                ) : null}
                {canAccessWorkspace && activeProfile ? (
                  <BrowserPage
                    key={JSON.stringify([activeProfile.id, activeProfile.database])}
                    connectionId={activeProfile.id}
                    activeDatabase={activeProfile.database}
                    isCluster={Boolean(activeProfile.cluster)}
                    onProfileChanged={handleProfileChanged}
                    databaseSwitching={switchingConnections.has(activeProfile.id)}
                    onDatabaseSwitchingChange={(switching) =>
                      handleDatabaseSwitching(activeProfile.id, switching)
                    }
                    scanCount={settings.scan_count}
                    active={activeSection === "browser"}
                  />
                ) : null}
                {canAccessWorkspace &&
                activeProfile &&
                activeSection === "search-query" ? (
                  <SearchPage connectionId={activeProfile.id} />
                ) : null}
                {canAccessWorkspace &&
                activeProfile &&
                activeSection === "workbench" ? (
                  <WorkbenchPage
                    connectionId={activeProfile.id}
                    defaultFormat={settings.result_format}
                    defaultContinueOnError={settings.continue_on_error}
                    initialCommand={pendingWorkbenchCommand ?? undefined}
                    onCommandConsumed={() => setPendingWorkbenchCommand(null)}
                  />
                ) : null}
                {canAccessWorkspace &&
                activeProfile &&
                activeSection === "database" ? (
                  <DatabasePage
                    connectionId={activeProfile.id}
                    activeDatabase={activeProfile.database}
                    onProfileChanged={handleProfileChanged}
                    databaseSwitching={switchingConnections.has(activeProfile.id)}
                    onSwitchingChange={(switching) =>
                      handleDatabaseSwitching(activeProfile.id, switching)
                    }
                    isCluster={Boolean(activeProfile.cluster)}
                    onOpenTopology={() => setActiveSection("topology")}
                  />
                ) : null}
                {canAccessWorkspace && activeProfile && activeSection === "cli" ? (
                  <CliPage
                    connectionId={activeProfile.id}
                    database={activeProfile.database}
                    isCluster={Boolean(activeProfile.cluster)}
                  />
                ) : null}
                {canAccessWorkspace &&
                activeProfile &&
                activeSection === "database-analysis" ? (
                  <DatabaseAnalysisPage
                    connectionId={activeProfile.id}
                    activeDatabase={activeProfile.database}
                  />
                ) : null}
                {canAccessWorkspace &&
                activeProfile &&
                activeSection === "observability" ? (
                  <ObservabilityPage
                    connectionId={activeProfile.id}
                    isCluster={Boolean(activeProfile.cluster)}
                  />
                ) : null}
                {canAccessWorkspace &&
                activeProfile?.cluster &&
                activeSection === "topology" ? (
                  <TopologyPage connectionId={activeProfile.id} />
                ) : null}
                {activeSection === "query-library" ? (
                  <QueryLibraryPage
                    onFill={(command) => {
                      setPendingWorkbenchCommand(command);
                      setActiveSection(canAccessWorkspace ? "workbench" : "connections");
                    }}
                  />
                ) : null}
                {activeSection === "settings" ? (
                  <SettingsPage settings={settings} onSaved={handleSettingsSaved} />
                ) : null}
              </section>
              <BulkTaskPanel />
            </section>
          </main>
        </div>
        {/* 挂到 body，切到其他工作台后仍能看到未读完的错误详情。 */}
        {createPortal(<Toaster id={REDIS_TOASTER_ID} theme={theme} />, document.body)}
      </RedisWorkspaceContext.Provider>
    );
  },
);

export default RedisWorkspace;
