import { isTauri } from "@tauri-apps/api/core";
import { redisCommands } from "../../lib/binaryIpc";
import type {
  BulkTask,
} from "../../../../ipc/bindings";

export type {
  BulkTask,
} from "../../../../ipc/bindings";

function isBrowserPreview(): boolean {
  return (
    typeof window !== "undefined" &&
    import.meta.env.MODE !== "test" &&
    !isTauri()
  );
}

export const listBulkTasks = () =>
  isBrowserPreview()
    ? Promise.resolve<BulkTask[]>([])
    : redisCommands.listBulkTasks();
export const cancelBulkTask = async (taskId: string): Promise<void> => { await redisCommands.cancelBulkTask(taskId); };
export const startBulkDelete = (connectionId: string, keys: string[]): Promise<BulkTask> => redisCommands.startBulkDelete({ connection_id: connectionId, keys });
export const BULK_TASKS_CHANGED = "redix-bulk-tasks-changed";
export const BULK_TASK_FINISHED = "redix-bulk-task-finished";
