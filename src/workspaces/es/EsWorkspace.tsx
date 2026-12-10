import "./styles/es-workspace.css";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  Component,
  Suspense,
  forwardRef,
  lazy,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  type MouseEvent,
  type ReactNode,
} from "react";
import { Loader2 } from "lucide-react";
import { Link, MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import { Toaster } from "sonner";
import { queryClient } from "./lib/query-client";
import { CONSOLE_WORKSPACE_PATH } from "./lib/console-error-logs-panel";
import { ConnectionsPage } from "./pages/connections-page";
import { RootRedirect } from "./pages/root-redirect";
import { AppStateProvider, useAppActions, useAppStateField } from "./providers/app-state";
import { EsHostProvider } from "./providers/workspace-context";
import type { ConnectionProfile, SshProfile } from "./types/connections";

const ConsolePage = lazy(() =>
  import("./pages/console-page").then((module) => ({ default: module.ConsolePage })),
);
const AdminPage = lazy(() =>
  import("./pages/admin-page").then((module) => ({ default: module.AdminPage })),
);
const StatusPage = lazy(() =>
  import("./pages/status-page").then((module) => ({ default: module.StatusPage })),
);
const ErrorLogsPage = lazy(() =>
  import("./pages/error-logs-page").then((module) => ({ default: module.ErrorLogsPage })),
);

export type EsWorkspaceHandle = {
  openConnections: () => void;
  openNewConnection: () => void;
  openConnection: (connectionId: string) => void;
  toggleSidebar: () => void;
  refreshTerminalSshHosts: () => void;
};

export type EsWorkspaceProps = {
  active: boolean;
  theme: "light" | "dark";
  onBackToDataHome?: () => void;
  onOpenTerminalSsh?: () => void;
  onConnectionsChange?: (connections: ConnectionProfile[], sshProfiles: SshProfile[]) => void;
};

class PageLoadBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    if (this.state.failed) {
      return (
        <div role="alert" className="flex h-full min-h-full flex-col items-center justify-center gap-4 text-foreground">
          <p>页面加载失败，请重新打开页面。</p>
          <div className="flex gap-4">
            <Link to="/connections">返回连接页</Link>
            <button type="button" onClick={() => this.setState({ failed: false })}>
              重试加载
            </button>
          </div>
        </div>
      );
    }

    return this.props.children;
  }
}

type InnerBridgeProps = {
  theme: "light" | "dark";
  registerHandle: (handle: EsWorkspaceHandle | null) => void;
};

function EsWorkspaceInner({ theme, registerHandle }: InnerBridgeProps) {
  const ready = useAppStateField("ready");
  const { setCurrentConnection, refreshTerminalSshHosts } = useAppActions();
  const navigate = useNavigate();
  const location = useLocation();

  useEffect(() => {
    registerHandle({
      openConnections: () => {
        navigate("/connections");
      },
      openNewConnection: () => {
        navigate("/connections?new=1");
      },
      openConnection: (connectionId: string) => {
        setCurrentConnection(connectionId);
        navigate(CONSOLE_WORKSPACE_PATH);
      },
      toggleSidebar: () => {
        window.dispatchEvent(new CustomEvent("cs:es-toggle-sidebar"));
      },
      refreshTerminalSshHosts: () => {
        void refreshTerminalSshHosts();
      },
    });
    return () => registerHandle(null);
  }, [navigate, refreshTerminalSshHosts, registerHandle, setCurrentConnection]);

  return (
    <>
      {ready ? (
        <PageLoadBoundary key={location.pathname}>
          <Suspense
            fallback={
              <div role="status" className="flex h-full min-h-full items-center justify-center text-foreground">
                正在加载 Elasticsearch 工作台...
              </div>
            }
          >
            <Routes>
              <Route path="/" element={<RootRedirect />} />
              <Route path="/connections" element={<ConnectionsPage />} />
              <Route path="/console" element={<ConsolePage />} />
              <Route path="/admin" element={<AdminPage />} />
              <Route path="/status" element={<StatusPage />} />
              <Route path="/logs" element={<ErrorLogsPage />} />
              <Route path="*" element={<RootRedirect />} />
            </Routes>
          </Suspense>
        </PageLoadBoundary>
      ) : (
        <div className="flex h-full min-h-full items-center justify-center">
          <div className="glass-panel flex items-center gap-3 px-6 py-5 text-sm font-semibold text-foreground">
            <Loader2 className="h-5 w-5 animate-spin text-primary" />
            正在加载本地连接与请求...
          </div>
        </div>
      )}
      <Toaster richColors position="top-right" theme={theme} />
    </>
  );
}

export const EsWorkspace = forwardRef<EsWorkspaceHandle, EsWorkspaceProps>(
  function EsWorkspace(
    { active, theme, onBackToDataHome, onOpenTerminalSsh, onConnectionsChange },
    ref,
  ) {
    const innerHandleRef = useRef<EsWorkspaceHandle | null>(null);

    useImperativeHandle(
      ref,
      () => ({
        openConnections: () => innerHandleRef.current?.openConnections(),
        openNewConnection: () => innerHandleRef.current?.openNewConnection(),
        openConnection: (connectionId: string) => innerHandleRef.current?.openConnection(connectionId),
        toggleSidebar: () => innerHandleRef.current?.toggleSidebar(),
        refreshTerminalSshHosts: () => innerHandleRef.current?.refreshTerminalSshHosts(),
      }),
      [],
    );

    const hostValue = useMemo(
      () => ({
        active,
        theme,
        onBackToDataHome,
        onOpenTerminalSsh,
        onConnectionsChange,
      }),
      [active, theme, onBackToDataHome, onOpenTerminalSsh, onConnectionsChange],
    );

    const handleClickCapture = (event: MouseEvent<HTMLDivElement>) => {
      const target = event.target;
      if (target instanceof Element && event.metaKey && target.closest("a")) {
        event.preventDefault();
      }
    };

    return (
      <div
        className="es-workspace-root"
        onContextMenu={(event) => event.preventDefault()}
        onClickCapture={handleClickCapture}
      >
        <QueryClientProvider client={queryClient}>
          <EsHostProvider value={hostValue}>
            <AppStateProvider>
              <MemoryRouter initialEntries={["/connections"]}>
                <EsWorkspaceInner
                  theme={theme}
                  registerHandle={(handle) => {
                    innerHandleRef.current = handle;
                  }}
                />
              </MemoryRouter>
            </AppStateProvider>
          </EsHostProvider>
        </QueryClientProvider>
      </div>
    );
  },
);
