import {
  RedisWorkspace,
  type RedisWorkspaceHandle,
  type RedisWorkspaceProps,
} from "../workspaces/redis/RedisWorkspace";
import { redisPaletteItems } from "./paletteItems";
import { mountWorkspace, type WorkspaceController, type WorkspaceHost } from "./workspace";

export function initRedisWorkspace(host: WorkspaceHost): WorkspaceController {
  const { handle, controls } = mountWorkspace<RedisWorkspaceHandle, RedisWorkspaceProps>(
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
    toggleSidebar: () => handle()?.toggleSidebar(),
    reload: (mode) => handle()?.reload(mode),
    openConnections: () => handle()?.openConnections(),
    openNewConnection: () => handle()?.openNewConnection(),
    openConnection: (id) => handle()?.openConnection(id),
    refreshSshHosts: () => handle()?.refreshTerminalSshHosts(),
  };
}
