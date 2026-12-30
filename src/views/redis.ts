import {
  RedisWorkspace,
  type RedisWorkspaceHandle,
  type RedisWorkspaceProps,
} from "../workspaces/redis/RedisWorkspace";
import { redisPaletteItems } from "./paletteItems";
import { mountWorkspace, type WorkspaceController, type WorkspaceHost } from "./workspace";

export function initRedisWorkspace(host: WorkspaceHost): WorkspaceController {
  const { handle, run, controls } = mountWorkspace<RedisWorkspaceHandle, RedisWorkspaceProps>(
    "#redisWorkspaceRoot",
    { workspace: "Redis" },
    RedisWorkspace,
    host,
    {
      onThemeChange: host.onThemeChange,
      onOpenTerminalSsh: host.onOpenSshHosts,
      onConnectionsChange(profiles) {
        host.onCountChange(profiles.length);
        host.onConnectionsChange(redisPaletteItems(profiles));
      },
    },
  );
  return {
    ...controls,
    toggleSidebar: () => run((workspace) => workspace.toggleSidebar()),
    reload: (mode) => handle()?.reload(mode),
    openConnections: () => run((workspace) => workspace.openConnections()),
    openNewConnection: () => run((workspace) => workspace.openNewConnection()),
    openConnection: (id) => run((workspace) => workspace.openConnection(id)),
    refreshSshHosts: () => handle()?.refreshTerminalSshHosts(),
  };
}
