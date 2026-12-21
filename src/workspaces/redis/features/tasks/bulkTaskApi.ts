import { isTauri } from "@tauri-apps/api/core";
import { redisCommands } from "../../lib/binaryIpc";

function isBrowserPreview(): boolean {
  return (
    typeof window !== "undefined" &&
    import.meta.env.MODE !== "test" &&
    !isTauri()
  );
}

export interface BulkTask {
  id: string;
  connection_id: string;
  total: number;
  processed: number;
  deleted: number;
  failed: number;
  status: "running" | "completed" | "partial_failure" | "cancelled";
  cancel_requested: boolean;
}
export const listBulkTasks = () =>
  isBrowserPreview()
    ? Promise.resolve<BulkTask[]>([])
    : redisCommands.listBulkTasks();
export const cancelBulkTask = async (taskId: string): Promise<void> => { await redisCommands.cancelBulkTask(taskId); };
export const startBulkDelete = (connectionId: string, keys: string[]): Promise<BulkTask> => redisCommands.startBulkDelete({ connection_id: connectionId, keys });
export const BULK_TASKS_CHANGED = "redix-bulk-tasks-changed";
export const BULK_TASK_FINISHED = "redix-bulk-task-finished";
