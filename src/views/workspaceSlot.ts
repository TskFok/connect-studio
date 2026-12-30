import type { WorkspaceDefinition, WorkspaceHandle, WorkspaceView } from "./workspace";

export type SlotState =
  | { status: "idle" | "loading" }
  | { status: "failed"; error: unknown }
  /** 后端未能启动该工作台，本次运行不加载。 */
  | { status: "unavailable"; reason: string }
  | { status: "mounted"; View: WorkspaceView };

/** 一个工作台的位置：首次打开时才加载和挂载，之后一直保持挂载。 */
export interface WorkspaceSlot {
  /** 已允许挂载；此后工作台可能读写数据。 */
  mounted: () => boolean;
  /** 工作台的操作；尚未渲染完成或界面出错时为 null。 */
  handle: () => WorkspaceHandle | null;
  /** 传给工作台组件的 ref。 */
  attach: (handle: WorkspaceHandle | null) => void;
  /** 开始加载；已加载或正在加载时不做任何事，上次加载失败时重试。 */
  open: () => void;
  /** 执行一次操作；尚不可用时先加载，等工作台渲染后按顺序执行。 */
  run: (action: (handle: WorkspaceHandle) => void) => void;
}

export function createWorkspaceSlot(workspace: WorkspaceDefinition, options: {
  onStateChange: (state: SlotState) => void;
  /** 允许挂载前等待，例如整体备份正在读写数据。 */
  whenMountable: () => Promise<void>;
}): WorkspaceSlot {
  const pending: ((handle: WorkspaceHandle) => void)[] = [];
  let status: SlotState["status"] = "idle";
  let current: WorkspaceHandle | null = null;

  function setState(state: SlotState): void {
    status = state.status;
    options.onStateChange(state);
  }

  async function load(): Promise<void> {
    setState({ status: "loading" });
    try {
      const View = await workspace.load();
      await options.whenMountable();
      setState({ status: "mounted", View });
    } catch (error) {
      console.error(`加载${workspace.label}工作台失败：`, error);
      setState({ status: "failed", error });
    }
  }

  function open(): void {
    if (status === "idle" || status === "failed") void load();
  }

  return {
    mounted: () => status === "mounted",
    handle: () => current,
    attach(handle) {
      current = handle;
      if (handle) for (const action of pending.splice(0)) action(handle);
    },
    open,
    run(action) {
      if (current) {
        action(current);
        return;
      }
      pending.push(action);
      open();
    },
  };
}
