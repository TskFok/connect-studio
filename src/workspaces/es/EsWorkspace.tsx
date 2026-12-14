import type { BackupMode } from "../../views/backup";
import "./styles/es-workspace.css";
import { QueryClientProvider } from "@tanstack/react-query";
import {
  Suspense,
  forwardRef,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  type MouseEvent,
} from "react";
import { Loader2 } from "lucide-react";
import { Link, MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import { Toaster } from "sonner";
import { logPreloadFailure, PageLoadBoundary } from "./components/page-load-boundary";
import { createRetryableLazy } from "./lib/retryable-lazy";
import { queryClient } from "./lib/query-client";
import { CONSOLE_WORKSPACE_PATH } from "./lib/console-error-logs-panel";
import { ConnectionsPage } from "./pages/connections-page";
import { RootRedirect } from "./pages/root-redirect";
import { AppStateProvider, useAppActions, useAppStateField } from "./providers/app-state";
import { EsHostProvider } from "./providers/workspace-context";
import type { ConnectionProfile, SshProfile } from "./types/connections";

const ConsolePage = createRetryableLazy(async () => ({
  default: (await import("./pages/console-page")).ConsolePage,
}));
const AdminPage = createRetryableLazy(async () => ({
  default: (await import("./pages/admin-page")).AdminPage,
}));
const StatusPage = createRetryableLazy(async () => ({
  default: (await import("./pages/status-page")).StatusPage,
}));
const ErrorLogsPage = createRetryableLazy(async () => ({
  default: (await import("./pages/error-logs-page")).ErrorLogsPage,
}));

export type EsWorkspaceHandle = {
  openConnections: () => void;
  openNewConnection: () => void;
  openConnection: (connectionId: string) => void;
  toggleSidebar: () => void;
  refreshTerminalSshHosts: () => void;
  flushBackupState: () => Promise<() => void>;
  reload: (mode?: BackupMode) => Promise<void>;
};

export type EsWorkspaceProps = {
  active: boolean;
  theme: "light" | "dark";
  onBackToDataHome?: () => void;
  onOpenTerminalSsh?: () => void;
  onConnectionsChange?: (connections: ConnectionProfile[], sshProfiles: SshProfile[]) => void;
};

type InnerBridgeProps = {
  active: boolean;
  theme: "light" | "dark";
  registerHandle: (handle: EsWorkspaceHandle | null) => void;
};

function EsWorkspaceInner({ active, theme, registerHandle }: InnerBridgeProps) {
  const ready = useAppStateField("ready");
  const { setCurrentConnection, refreshTerminalSshHosts, flushBackupState, reloadBackupState } = useAppActions();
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
      flushBackupState,
      async reload(mode = "merge") {
        if (mode === "replace") {
          navigate("/connections");
          queryClient.clear();
        }
        await reloadBackupState();
      },
      refreshTerminalSshHosts: () => {
        void refreshTerminalSshHosts();
      },
    });
    return () => registerHandle(null);
  }, [navigate, refreshTerminalSshHosts, flushBackupState, reloadBackupState, registerHandle, setCurrentConnection]);

  useEffect(() => {
    if (!active) return;
    const onPreloadError = (event: Event) => logPreloadFailure(event, location.pathname);
    window.addEventListener("vite:preloadError", onPreloadError);
    return () => window.removeEventListener("vite:preloadError", onPreloadError);
  }, [active, location.pathname]);

  return (
    <>
      {ready ? (
        <PageLoadBoundary
          key={location.pathname}
          pathname={location.pathname}
          backLink={<Link to="/connections">返回连接页</Link>}
        >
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
        async flushBackupState() {
          if (!innerHandleRef.current) throw new Error("Elasticsearch 工作台正在初始化，请稍后重试。");
          return innerHandleRef.current.flushBackupState();
        },
        async reload(mode = "merge") {
          await innerHandleRef.current?.reload(mode);
        },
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
                  active={active}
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
