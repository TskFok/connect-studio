import { QueryClientProvider } from "@tanstack/react-query";
import { useMemo, useRef } from "react";
import { queryClient } from "../lib/queryClient";
import { BackupDialog } from "./BackupDialog";
import { CommandPalette } from "./CommandPalette";
import { FeatureIntroDialog } from "./FeatureIntroDialog";
import { WORKSPACES } from "./registry";
import { ShellProvider, type Shell } from "./shell";
import { ShellPart } from "./ShellPart";
import { Titlebar } from "./Titlebar";
import { useGlobalShortcuts } from "./useGlobalShortcuts";
import type { HostDialogHandle } from "./useHostDialog";
import { WorkspacePane } from "./WorkspacePane";

/**
 * 整个应用的界面。这里不订阅任何状态，因此只渲染一次；各部件自行订阅需要的部分。
 *
 * 工作台内弹窗的 React 事件会沿组件树冒泡到这里，即使节点挂在 body 上。
 * 不要在工作台的祖先节点上绑定事件，全局按键统一放在 useGlobalShortcuts。
 */
export function AppShell({ shell }: { shell: Shell }) {
  const intro = useRef<HostDialogHandle>(null);
  const backup = useRef<HostDialogHandle>(null);
  useGlobalShortcuts(shell, useMemo(() => [backup, intro], []));

  return (
    <QueryClientProvider client={queryClient}>
      <ShellProvider value={shell}>
        <div className="window">
          <ShellPart name="顶栏">
            <Titlebar
              onOpenIntro={(opener) => intro.current?.open(opener)}
              onOpenBackup={(opener) => backup.current?.open(opener)}
            />
          </ShellPart>
          <div className="stage">
            {WORKSPACES.map((workspace) => <WorkspacePane key={workspace.id} workspace={workspace} />)}
            <ShellPart name="全局搜索"><CommandPalette /></ShellPart>
          </div>
        </div>
        <ShellPart name="功能介绍"><FeatureIntroDialog ref={intro} /></ShellPart>
        <ShellPart name="整体备份"><BackupDialog ref={backup} /></ShellPart>
      </ShellProvider>
    </QueryClientProvider>
  );
}
