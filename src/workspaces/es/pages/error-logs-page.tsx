import { PanelLeftOpen } from "lucide-react";
import { Navigate, useNavigate } from "react-router-dom";
import { EsHomeSidebar } from "../components/connections/es-home-sidebar";
import { ErrorLogsPanel } from "../components/console/error-logs-panel";
import { EsSheetNavigation, type EsWorkspaceSection } from "../components/es-sheet-navigation";
import { Button } from "../components/ui/button";
import { CONSOLE_ERROR_LOGS_PATH, CONSOLE_WORKSPACE_PATH } from "../lib/console-error-logs-panel";
import { useEsSidebarVisibility } from "../lib/use-es-sidebar-visibility";
import { useAppState } from "../providers/app-state";
import { useEsHost } from "../providers/workspace-context";

export function ErrorLogsPage() {
  const navigate = useNavigate();
  const host = useEsHost();
  const {
    currentConnection,
    connections = [],
    errorLogs = [],
    setCurrentConnection,
  } = useAppState();
  const { sidebarVisible, toggleSidebar } = useEsSidebarVisibility(host.active);

  if (currentConnection) {
    return <Navigate to={CONSOLE_ERROR_LOGS_PATH} replace />;
  }

  function handleNavigate(section: EsWorkspaceSection) {
    if (section === "connections") {
      navigate("/connections");
    }
  }

  function handleOpenConnection(connectionId: string) {
    setCurrentConnection?.(connectionId);
    navigate(CONSOLE_WORKSPACE_PATH);
  }

  return (
    <div className="app-shell" onContextMenu={(event) => event.preventDefault()}>
      <div className="flex h-full min-h-0 gap-[10px]">
        {sidebarVisible ? (
          <aside
            className="app-sidebar flex"
            aria-label="Elasticsearch 侧边栏"
            style={{ width: 240 }}
          >
            <EsHomeSidebar
              currentSection="error-logs"
              connections={connections}
              currentConnectionId={null}
              errorLogCount={errorLogs.length}
              onNavigate={handleNavigate}
              onOpenConnection={handleOpenConnection}
              onCreateConnection={() => navigate("/connections?new=1")}
              onBackToDataHome={host.onBackToDataHome}
              onCollapse={toggleSidebar}
            />
          </aside>
        ) : null}
        <main className="cs-sheet workspace-main">
          {!sidebarVisible ? (
            <header className="es-sheet-header">
              <Button
                variant="ghost"
                size="icon"
                aria-label="展开侧栏"
                title="展开侧栏 (⌘B)"
                onClick={toggleSidebar}
              >
                <PanelLeftOpen className="h-4 w-4" />
              </Button>
              <EsSheetNavigation
                current="error-logs"
                hasConnection={false}
                onNavigate={handleNavigate}
              />
            </header>
          ) : null}
          <div className="es-sheet-body">
            <ErrorLogsPanel closeTitle="返回连接页" onClose={() => navigate("/connections")} />
          </div>
        </main>
      </div>
    </div>
  );
}
