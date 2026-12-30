import { useCallback } from "react";
import { RedisWorkspace } from "../workspaces/redis/RedisWorkspace";
import type { ConnectionProfile } from "../workspaces/redis/lib/types";
import { redisPaletteItems } from "./paletteItems";
import type { WorkspaceViewProps } from "./workspace";

export function RedisView({ active, theme, host, ref }: WorkspaceViewProps) {
  const onConnectionsChange = useCallback((profiles: ConnectionProfile[]) => {
    host.onCountChange(profiles.length);
    host.onConnectionsChange(redisPaletteItems(profiles));
  }, [host]);
  return (
    <RedisWorkspace
      ref={ref}
      active={active}
      theme={theme}
      onThemeChange={host.onThemeChange}
      onOpenTerminalSsh={host.onOpenSshHosts}
      onConnectionsChange={onConnectionsChange}
    />
  );
}
