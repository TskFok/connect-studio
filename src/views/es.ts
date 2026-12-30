import { EsWorkspace, type EsWorkspaceHandle, type EsWorkspaceProps } from "../workspaces/es/EsWorkspace";
import { PageLoadBoundary } from "../workspaces/es/components/page-load-boundary";
import { esPaletteItems } from "./paletteItems";
import { mountWorkspace, type WorkspaceController, type WorkspaceHost } from "./workspace";

export function initEsWorkspace(host: WorkspaceHost): WorkspaceController {
  const { handle, controls } = mountWorkspace<EsWorkspaceHandle, EsWorkspaceProps>(
    "#esWorkspaceRoot",
    {
      workspace: "Elasticsearch",
      // PageLoadBoundary 已记录包含路由的脱敏错误。
      isSelfReportingBoundary: (boundary) => boundary instanceof PageLoadBoundary,
    },
    EsWorkspace,
    host,
    {
      onOpenTerminalSsh: host.onOpenSshHosts,
      onConnectionsChange(connections, sshProfiles) {
        host.onCountChange(connections.length);
        host.onConnectionsChange(esPaletteItems(connections, sshProfiles));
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
    async flushBackupState() {
      const workspace = handle();
      if (!workspace) throw new Error("工作台正在初始化，请稍后重试。");
      return workspace.flushBackupState();
    },
  };
}
