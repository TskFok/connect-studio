import "./index.css";
import { forwardRef, useEffect, useImperativeHandle, useLayoutEffect, useRef } from "react";
import { MemoryRouter, Navigate, Route, Routes, useNavigate } from "react-router-dom";
import { createLazyPage } from "./components/layout/LazyPage";
import { MainLayout } from "./components/layout/MainLayout";
import { HostKeyTrustDialog } from "./components/ssh/HostKeyTrustDialog";
import { loadConnectionCatalog } from "./lib/connectionCatalog";
import { useAppStore } from "./store";

const Connections = createLazyPage(
  () => import("./pages/Connections").then((m) => ({ default: m.Connections })),
  "连接管理",
);
const Settings = createLazyPage(
  () => import("./pages/Settings").then((m) => ({ default: m.Settings })),
  "设置",
);
const Diagnostics = createLazyPage(
  () => import("./pages/Diagnostics").then((m) => ({ default: m.Diagnostics })),
  "诊断",
);

export interface TerminalWorkspaceHandle {
  toggleSidebar: () => void;
  navigateToConnections: () => void;
  reload: () => Promise<void>;
}

export interface TerminalWorkspaceProps {
  active: boolean;
  theme: "light" | "dark";
  onBadgeCountChange?: (count: number) => void;
  onThemeChange?: (theme: "light" | "dark") => void;
}

interface RouterBridgeProps {
  onNavigateReady: (fn: (path: string) => void) => void;
}

function RouterBridge({ onNavigateReady }: RouterBridgeProps) {
  const navigate = useNavigate();

  // 在 TerminalWorkspace 的命令式接口可用之前注册，使挂载后立即执行的跳转不会丢失。
  useLayoutEffect(() => {
    onNavigateReady((path) => navigate(path));
  }, [navigate, onNavigateReady]);

  return null;
}

export const TerminalWorkspace = forwardRef<
  TerminalWorkspaceHandle,
  TerminalWorkspaceProps
>(function TerminalWorkspace(
  { active, theme, onBadgeCountChange, onThemeChange },
  ref,
) {
  const storeTheme = useAppStore((s) => s.theme);
  const connectionsCount = useAppStore((s) => s.connectionsLoaded ? s.connections.length : null);
  const openTerminalCount = useAppStore((s) => s.openTerminalCount);
  const setWorkspaceActive = useAppStore((s) => s.setWorkspaceActive);
  const setStoreTheme = useAppStore((s) => s.setTheme);
  const toggleSidebar = useAppStore((s) => s.toggleSidebar);

  const navigateRef = useRef<((path: string) => void) | null>(null);
  const syncingFromHostRef = useRef(false);
  const lastHostThemeRef = useRef(theme);

  useEffect(() => {
    setWorkspaceActive(active);
  }, [active, setWorkspaceActive]);

  // 宿主顶栏切换主题 -> 同步到终端工作台 store
  useEffect(() => {
    lastHostThemeRef.current = theme;
    if (useAppStore.getState().theme !== theme) {
      syncingFromHostRef.current = true;
      setStoreTheme(theme);
      syncingFromHostRef.current = false;
    }
  }, [theme, setStoreTheme]);

  // 终端设置页切换主题 -> 反向通知宿主顶栏
  useEffect(() => {
    if (syncingFromHostRef.current) return;
    if (storeTheme !== lastHostThemeRef.current) {
      lastHostThemeRef.current = storeTheme;
      onThemeChange?.(storeTheme);
    }
  }, [storeTheme, onThemeChange]);

  // 顶栏「终端」徽标：优先展示已打开的终端标签数，无打开标签时展示已保存连接数
  useEffect(() => {
    const count = openTerminalCount > 0 ? openTerminalCount : connectionsCount;
    if (count !== null) onBadgeCountChange?.(count);
  }, [openTerminalCount, connectionsCount, onBadgeCountChange]);

  useImperativeHandle(
    ref,
    () => ({
      toggleSidebar() {
        toggleSidebar();
      },
      async reload() {
        await loadConnectionCatalog(true);
      },
      navigateToConnections() {
        navigateRef.current?.("/connections");
      },
    }),
    [toggleSidebar],
  );

  return (
    <div
      className="terminal-workspace-root"
      onContextMenu={(e) => e.preventDefault()}
    >
      <MemoryRouter initialEntries={["/connections"]}>
        <RouterBridge
          onNavigateReady={(fn) => {
            navigateRef.current = fn;
          }}
        />
        <Routes>
          <Route element={<MainLayout />}>
            <Route path="/" element={<Navigate to="/connections" replace />} />
            <Route path="/connections" element={<Connections />} />
            <Route path="/file-transfer" element={<></>} />
            <Route path="/file-transfer/:connectionId" element={<></>} />
            <Route path="/terminal" element={<></>} />
            <Route path="/settings" element={<Settings />} />
            <Route path="/diagnostics" element={<Diagnostics />} />
          </Route>
        </Routes>
        <HostKeyTrustDialog />
      </MemoryRouter>
    </div>
  );
});
