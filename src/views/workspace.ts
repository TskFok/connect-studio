import type { ComponentType, RefCallback } from "react";
import type { BackupMode } from "../ipc/bindings";
import type { PaletteItem, WorkspaceId } from "../types";

export type Theme = "light" | "dark";

/** 顶栏环境按钮的内容。 */
export interface EnvironmentSummary {
  label: string;
  title: string;
}

/** 外壳提供给工作台的回调，在工作台的整个生命周期内保持不变。 */
export interface WorkspaceHost {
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
 * 工作台通过 ref 提供给外壳的操作。可选方法是部分工作台才有的能力，外壳按方法是否存在来调用，
 * 不按工作台名称区分。
 */
export interface WorkspaceHandle {
  toggleSidebar: () => void;
  /** 整体备份导入后重新读取数据。 */
  reload: (mode: BackupMode) => Promise<void> | void;

  openConnections?: () => void;
  openNewConnection?: () => void;
  openConnection?: (connectionId: string) => void;
  /** 管理供其他工作台复用的 SSH 主机。 */
  openSshHosts?: () => void;
  /** 终端的 SSH 主机变化后，更新可选主机列表。 */
  refreshTerminalSshHosts?: () => void;
  openEnvironment?: () => void;
  /** 整体备份前保存未落盘的数据并暂停写入，返回恢复写入的函数。 */
  flushBackupState?: () => Promise<() => void>;
}

export interface WorkspaceViewProps {
  /** 是否为当前显示的工作台。 */
  active: boolean;
  theme: Theme;
  host: WorkspaceHost;
  ref: RefCallback<WorkspaceHandle>;
}

export type WorkspaceView = ComponentType<WorkspaceViewProps>;

/** 不加载工作台也能得到的目录：顶栏数量与可从全局搜索打开的连接，不含任何凭据。 */
export interface WorkspaceDirectory {
  count: number;
  connections?: PaletteItem[];
}

/** 注册表中的一项：外壳在工作台加载之前就需要知道的信息。 */
export interface WorkspaceDefinition {
  id: WorkspaceId;
  label: string;
  /** 加载工作台代码；首次打开时才调用。 */
  load: () => Promise<WorkspaceView>;
  /** 工作台加载之前，由后端查询目录；加载后以工作台上报的数据为准。 */
  directory: () => Promise<WorkspaceDirectory>;
  /** 可从全局搜索打开连接。 */
  hasConnections?: boolean;
  /** 管理供其他工作台复用的 SSH 主机。 */
  providesSshHosts?: boolean;
  /** 整体备份前必须先落盘。工作台已打开却无法落盘（例如界面出错）时，备份会中止而不是遗漏数据。 */
  flushesBeforeBackup?: boolean;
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
