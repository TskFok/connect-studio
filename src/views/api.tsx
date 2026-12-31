import { memo, useCallback } from "react";
import { createPortal } from "react-dom";
import { toast } from "sonner";
import { Toaster } from "../components/ui/toaster";
import {
  ApiWorkspace,
  type ApiWorkspaceEnvironmentSummary,
  type ApiWorkspaceHandle,
} from "../workspaces/api/ApiWorkspace";
import type { WorkspaceViewProps } from "./workspace";

const API_TOASTER_ID = "api";

/** 接口工作台不使用主题属性，切换主题时不需要重新渲染。 */
const Workspace = memo(ApiWorkspace);

export function ApiView({ active, theme, host, ref }: WorkspaceViewProps) {
  const attach = useCallback((workspace: ApiWorkspaceHandle | null) => {
    ref(workspace && {
      ...workspace,
      openEnvironment() {
        if (!workspace.openEnvironmentQuickEdit()) {
          // 固定 id，连续触发时更新同一条提示，不会叠加。
          toast.info("请先在左侧项目树中点击项目或打开项目接口，再编辑环境变量", {
            id: "api-environment-required",
            toasterId: API_TOASTER_ID,
            duration: 2600,
          });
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
    <>
      <Workspace
        ref={attach}
        active={active}
        onEndpointCountChange={host.onCountChange}
        onEnvironmentSummaryChange={onEnvironmentSummaryChange}
      />
      {createPortal(<Toaster id={API_TOASTER_ID} theme={theme} />, document.body)}
    </>
  );
}
