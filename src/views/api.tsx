import { memo, useCallback } from "react";
import { toast } from "../utils/dom";
import {
  ApiWorkspace,
  type ApiWorkspaceEnvironmentSummary,
  type ApiWorkspaceHandle,
} from "../workspaces/api/ApiWorkspace";
import type { WorkspaceViewProps } from "./workspace";

/** 接口工作台不使用主题属性，切换主题时不需要重新渲染。 */
const Workspace = memo(ApiWorkspace);

export function ApiView({ active, host, ref }: WorkspaceViewProps) {
  const attach = useCallback((workspace: ApiWorkspaceHandle | null) => {
    ref(workspace && {
      ...workspace,
      openEnvironment() {
        if (!workspace.openEnvironmentQuickEdit()) {
          toast("请先在左侧项目树中点击项目或打开项目接口，再编辑环境变量");
        }
      },
    });
  }, [ref]);
  const onEnvironmentSummaryChange = useCallback(({ visible, name }: ApiWorkspaceEnvironmentSummary) => {
    host.onEnvironmentChange(
      visible ? { label: name, title: `当前环境：${name}（点击编辑环境变量）` } : null,
    );
  }, [host]);
  return (
    <Workspace
      ref={attach}
      active={active}
      onEndpointCountChange={host.onCountChange}
      onEnvironmentSummaryChange={onEnvironmentSummaryChange}
    />
  );
}
