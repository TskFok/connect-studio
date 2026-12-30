import type { WorkspaceController, WorkspaceDefinition, WorkspaceHost } from "./workspace";
import { showWorkspaceLoadFailure, showWorkspaceLoading } from "./workspacePanel";

/** 一个工作台的位置：首次打开时才加载和挂载，之后一直保持挂载。 */
export interface WorkspaceSlot {
  /** 已挂载的控制器；尚未挂载时为 null。 */
  controller: () => WorkspaceController | null;
  /** 开始加载；已加载或正在加载时不做任何事，上次加载失败时重试。 */
  open: () => void;
  /** 执行一次操作；尚未挂载时先加载，挂载后按顺序执行。 */
  run: (action: (controller: WorkspaceController) => void) => void;
}

export function createWorkspaceSlot(workspace: WorkspaceDefinition, options: {
  /** 在挂载时调用，主题与激活状态取当时的值。 */
  createHost: () => WorkspaceHost;
  /** 允许挂载前等待，例如整体备份正在读写数据。 */
  whenMountable: () => Promise<void>;
}): WorkspaceSlot {
  const pending: ((controller: WorkspaceController) => void)[] = [];
  let controller: WorkspaceController | null = null;
  let loading = false;

  async function load(): Promise<void> {
    loading = true;
    showWorkspaceLoading(workspace);
    try {
      const init = await workspace.load();
      await options.whenMountable();
      controller = init(options.createHost());
    } catch (error) {
      console.error(`加载${workspace.label}工作台失败：`, error);
      showWorkspaceLoadFailure(workspace, error, open);
      return;
    } finally {
      loading = false;
    }
    for (const action of pending.splice(0)) action(controller);
  }

  function open(): void {
    if (!controller && !loading) void load();
  }

  return {
    controller: () => controller,
    open,
    run(action) {
      if (controller) {
        action(controller);
        return;
      }
      pending.push(action);
      open();
    },
  };
}
