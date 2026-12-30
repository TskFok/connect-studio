import { useCallback } from "react";
import { EsWorkspace } from "../workspaces/es/EsWorkspace";
import type { ConnectionProfile, SshProfile } from "../workspaces/es/types/connections";
import { esPaletteItems } from "./paletteItems";
import type { WorkspaceViewProps } from "./workspace";

export function EsView({ active, theme, host, ref }: WorkspaceViewProps) {
  const onConnectionsChange = useCallback((connections: ConnectionProfile[], sshProfiles: SshProfile[]) => {
    host.onCountChange(connections.length);
    host.onConnectionsChange(esPaletteItems(connections, sshProfiles));
  }, [host]);
  return (
    <EsWorkspace
      ref={ref}
      active={active}
      theme={theme}
      onOpenTerminalSsh={host.onOpenSshHosts}
      onConnectionsChange={onConnectionsChange}
    />
  );
}
