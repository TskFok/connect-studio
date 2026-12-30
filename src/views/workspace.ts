import { createElement, type ComponentType, type RefAttributes } from "react";
import type { BackupMode } from "../ipc/bindings";
import type { PaletteItem, WorkspaceId } from "../types";
import {
  mountWorkspaceRoot,
  type WorkspaceRootOptions,
} from "../components/workspace-error-boundary/workspaceRoot";
import { $req } from "../utils/dom";

export type Theme = "light" | "dark";

/** 顶栏环境按钮的内容。 */
export interface EnvironmentSummary {
  label: string;
  title: string;
}

/** 外壳提供给工作台的回调。 */
export interface WorkspaceHost {
  initialTheme: Theme;
  /** 挂载时是否为当前工作台。 */
  initialActive: boolean;
  /** 工作台内部切换了主题。 */
  onThemeChange: (theme: Theme) => void;
  /** 顶栏徽标的数量变化。 */
  onCountChange: (count: number) => void;
  /** 可从全局搜索打开的连接变化。 */
  onConnectionsChange: (items: PaletteItem[]) => void;
  /** 供其他工作台复用的 SSH 主机变化。 */
  onSshHostsChange: () => void;
  /** 请求前往管理 SSH 主机的工作台。 */
  onOpenSshHosts: () => void;
  /** 环境按钮的内容变化；没有可用的环境时为 null。 */
  onEnvironmentChange: (summary: EnvironmentSummary | null) => void;
}

/**
 * 外壳控制工作台的接口。可选方法是部分工作台才有的能力，外壳按方法是否存在来调用，
 * 不按工作台名称区分。
 */
export interface WorkspaceController {
  setActive: (active: boolean) => void;
  setTheme: (theme: Theme) => void;
  toggleSidebar: () => void;
  /** 整体备份导入后重新读取数据。 */
  reload: (mode: BackupMode) => Promise<void> | void;
  destroy: () => void;

  openConnections?: () => void;
  openNewConnection?: () => void;
  openConnection?: (connectionId: string) => void;
  /** 管理供其他工作台复用的 SSH 主机。 */
  openSshHosts?: () => void;
  /** 其他工作台的 SSH 主机变化后，更新可选主机列表。 */
  refreshSshHosts?: () => void;
  openEnvironment?: () => void;
  /** 整体备份前保存未落盘的数据并暂停写入，返回恢复写入的函数。 */
  flushBackupState?: () => Promise<() => void>;
}

/** 不加载工作台也能得到的目录：顶栏数量与可从全局搜索打开的连接，不含任何凭据。 */
export interface WorkspaceDirectory {
  count: number;
  connections?: PaletteItem[];
}

export type WorkspaceInit = (host: WorkspaceHost) => WorkspaceController;

/** 注册表中的一项：外壳在工作台加载之前就需要知道的信息。 */
export interface WorkspaceDefinition {
  id: WorkspaceId;
  label: string;
  /** 挂载容器的选择器。 */
  root: string;
  /** 加载工作台代码；首次打开时才调用。 */
  load: () => Promise<WorkspaceInit>;
  /** 工作台加载之前，由后端查询目录；加载后以工作台上报的数据为准。 */
  directory: () => Promise<WorkspaceDirectory>;
  /** 可从全局搜索打开连接。 */
  hasConnections?: boolean;
  /** 管理供其他工作台复用的 SSH 主机。 */
  providesSshHosts?: boolean;
  /** 工作台使用环境按钮；值为没有可用环境时的内容。 */
  environment?: EnvironmentSummary;
  shortcuts?: {
    /** 自行处理 Cmd/Ctrl+B，外壳不再处理，避免触发两次。 */
    ownsSidebarToggle?: boolean;
    /** 自行处理 Cmd/Ctrl+K，打开自己的命令面板。 */
    ownsCommandPalette?: boolean;
    /** Ctrl 组合键要传给远程终端（例如 tmux 的 Ctrl+B），外壳让出冲突的组合。 */
    passesCtrlToTerminal?: boolean;
  };
}

export interface WorkspaceProps {
  active: boolean;
  theme: Theme;
}

export interface MountedWorkspace<Handle> {
  /** 工作台的命令式接口；尚未渲染完成时返回 null。 */
  handle: () => Handle | null;
  /** 执行一次操作；尚未渲染完成时，等渲染后再按顺序执行。 */
  run: (action: (handle: Handle) => void) => void;
  controls: Pick<WorkspaceController, "setActive" | "setTheme" | "destroy">;
}

/** 把工作台组件挂载为独立的 React 根，并由外壳控制激活状态与主题。 */
export function mountWorkspace<Handle, Props extends WorkspaceProps>(
  container: string,
  options: WorkspaceRootOptions,
  component: ComponentType<Props & RefAttributes<Handle>>,
  host: WorkspaceHost,
  props: Omit<Props, keyof WorkspaceProps>,
): MountedWorkspace<Handle> {
  const root = mountWorkspaceRoot($req(container), options);
  const pending: ((handle: Handle) => void)[] = [];
  let current: Handle | null = null;
  const ref = (handle: Handle | null) => {
    current = handle;
    if (handle) for (const action of pending.splice(0)) action(handle);
  };
  let active = host.initialActive;
  let theme = host.initialTheme;

  const render = () => {
    root.render(createElement(component, { ...props, active, theme, ref } as Props & RefAttributes<Handle>));
  };
  render();

  return {
    handle: () => current,
    run(action) {
      if (current) action(current);
      else pending.push(action);
    },
    controls: {
      setActive(next) {
        if (active === next) return;
        active = next;
        render();
      },
      setTheme(next) {
        if (theme === next) return;
        theme = next;
        render();
      },
      destroy() {
        root.unmount();
      },
    },
  };
}
