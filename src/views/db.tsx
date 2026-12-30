import { useCallback, useLayoutEffect } from "react";
import { DbWorkspace } from "../workspaces/db/DbWorkspace";
import { getRuntimeInfo } from "../workspaces/db/services/tauriCommands";
import type { ConnectionConfig } from "../workspaces/db/types";
import { logStoredCrashBreadcrumbs, setRuntimeInfoBreadcrumb } from "../workspaces/db/utils/crashBreadcrumbs";
import { dbPaletteItems } from "./paletteItems";
import type { WorkspaceViewProps } from "./workspace";

export function DbView({ active, theme, host, ref }: WorkspaceViewProps) {
  // 布局阶段早于工作台内的 effect，记录的是上次运行留下的内容，而不是本次刚写入的。
  useLayoutEffect(() => {
    logStoredCrashBreadcrumbs();
    void getRuntimeInfo().then(setRuntimeInfoBreadcrumb).catch(() => undefined);
  }, []);

  const onConnectionsChange = useCallback((connections: ConnectionConfig[]) => {
    host.onCountChange(connections.length);
    host.onConnectionsChange(dbPaletteItems(connections));
  }, [host]);
  return (
    <DbWorkspace
      ref={ref}
      active={active}
      theme={theme}
      onThemeChange={host.onThemeChange}
      onOpenTerminalSsh={host.onOpenSshHosts}
      onConnectionsChange={onConnectionsChange}
    />
  );
}
