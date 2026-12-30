import { useCallback } from "react";
import { TerminalWorkspace } from "../workspaces/terminal/TerminalWorkspace";
import type { WorkspaceViewProps } from "./workspace";

export function TerminalView({ active, theme, host, ref }: WorkspaceViewProps) {
  const onBadgeCountChange = useCallback((count: number) => {
    host.onCountChange(count);
    // 主机增删后，其他工作台要更新可复用的 SSH 主机列表。
    host.onSshHostsChange();
  }, [host]);
  return (
    <TerminalWorkspace
      ref={ref}
      active={active}
      theme={theme}
      onBadgeCountChange={onBadgeCountChange}
      onThemeChange={host.onThemeChange}
    />
  );
}
