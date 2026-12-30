import { ApiWorkspace, type ApiWorkspaceHandle, type ApiWorkspaceProps } from "../workspaces/api/ApiWorkspace";
import { toast } from "../utils/dom";
import { mountWorkspace, type WorkspaceController, type WorkspaceHost, type WorkspaceProps } from "./workspace";

export function initApiWorkspace(host: WorkspaceHost): WorkspaceController {
  const { handle, run, controls } = mountWorkspace<ApiWorkspaceHandle, ApiWorkspaceProps & WorkspaceProps>(
    "#apiWorkspaceRoot",
    { workspace: "接口" },
    ApiWorkspace,
    host,
    {
      onEndpointCountChange: host.onCountChange,
      onEnvironmentSummaryChange({ visible, name }) {
        host.onEnvironmentChange(
          visible ? { label: name, title: `当前环境：${name}（点击编辑环境变量）` } : null,
        );
      },
    },
  );
  return {
    ...controls,
    toggleSidebar: () => run((workspace) => workspace.toggleSidebar()),
    reload: (mode) => handle()?.reload(mode),
    openEnvironment: () => run((workspace) => {
      if (!workspace.openEnvironmentQuickEdit()) {
        toast("请先在左侧项目树中点击项目或打开项目接口，再编辑环境变量");
      }
    }),
    async flushBackupState() {
      const workspace = handle();
      if (!workspace) throw new Error("接口工作台正在初始化，请稍后重试。");
      return workspace.flushBackupState();
    },
  };
}
