import { DbWorkspace, type DbWorkspaceHandle, type DbWorkspaceProps } from "../workspaces/db/DbWorkspace";
import { getRuntimeInfo } from "../workspaces/db/services/tauriCommands";
import { logStoredCrashBreadcrumbs, setRuntimeInfoBreadcrumb } from "../workspaces/db/utils/crashBreadcrumbs";
import { dbPaletteItems } from "./paletteItems";
import { mountWorkspace, type WorkspaceController, type WorkspaceHost } from "./workspace";

export function initDbWorkspace(host: WorkspaceHost): WorkspaceController {
  logStoredCrashBreadcrumbs();
  void getRuntimeInfo().then(setRuntimeInfoBreadcrumb).catch(() => undefined);

  const { handle, controls } = mountWorkspace<DbWorkspaceHandle, DbWorkspaceProps>(
    "#dbWorkspaceRoot",
    { workspace: "数据库" },
    DbWorkspace,
    host,
    {
      onThemeChange: host.onThemeChange,
      onOpenTerminalSsh: host.onOpenSshHosts,
      onConnectionsChange(connections) {
        host.onCountChange(connections.length);
        host.onConnectionsChange(dbPaletteItems(connections));
      },
    },
  );
  return {
    ...controls,
    toggleSidebar: () => handle()?.toggleSidebar(),
    reload: (mode) => handle()?.reload(mode),
    openConnections: () => handle()?.openConnections(),
    openNewConnection: () => handle()?.openNewConnection(),
    openConnection: (id) => handle()?.openConnection(id),
    refreshSshHosts: () => handle()?.refreshTerminalSshHosts(),
  };
}
