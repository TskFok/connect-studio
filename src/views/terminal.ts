import {
  TerminalWorkspace,
  type TerminalWorkspaceHandle,
  type TerminalWorkspaceProps,
} from "../workspaces/terminal/TerminalWorkspace";
import { mountWorkspace, type WorkspaceController, type WorkspaceHost } from "./workspace";

export function initTerminalWorkspace(host: WorkspaceHost): WorkspaceController {
  const { handle, run, controls } = mountWorkspace<TerminalWorkspaceHandle, TerminalWorkspaceProps>(
    "#terminalWorkspaceRoot",
    { workspace: "终端" },
    TerminalWorkspace,
    host,
    {
      onBadgeCountChange(count) {
        host.onCountChange(count);
        // 主机增删后，其他工作台要更新可复用的 SSH 主机列表。
        host.onSshHostsChange();
      },
      onThemeChange: host.onThemeChange,
    },
  );
  return {
    ...controls,
    toggleSidebar: () => run((workspace) => workspace.toggleSidebar()),
    reload: () => handle()?.reload(),
    openSshHosts: () => run((workspace) => workspace.navigateToConnections()),
  };
}
