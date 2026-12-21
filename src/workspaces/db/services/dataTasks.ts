import { commands } from "../../../ipc/bindings";
import { listen } from "@tauri-apps/api/event";
import type {
  DataEndpoint,
  DataTaskCapabilities,
  DataTaskRequest,
  DataTaskSnapshot,
  DataDiffPage,
  ExecuteDataTaskInput,
} from "../types/dataTasks";
export const getDataTaskCapabilities = (
  source: DataEndpoint,
  target: DataEndpoint
): Promise<DataTaskCapabilities> =>
  commands.getDataTaskCapabilities(source, target);
export const startDataTaskPreview = (
  taskId: string,
  request: DataTaskRequest
): Promise<DataTaskSnapshot> => commands.startDataTaskPreview(taskId, request);
export const getDataTask = (taskId: string): Promise<DataTaskSnapshot> =>
  commands.getDataTask(taskId);
export const getDataTaskDiff = (
  planId: string,
  tableId: string,
  cursor: string | null = null,
  pageSize = 50
): Promise<DataDiffPage> =>
  commands.getDataTaskDiff(
    planId,
    tableId,
    cursor,
    Math.max(1, Math.min(200, Math.floor(pageSize) || 50)),
  );
export const executeDataTask = (input: ExecuteDataTaskInput): Promise<DataTaskSnapshot> =>
  commands.executeDataTask(input);
export const cancelDataTask = (taskId: string): Promise<DataTaskSnapshot> =>
  commands.cancelDataTask(taskId);
export const listDataTasks = (): Promise<DataTaskSnapshot[]> =>
  commands.listDataTasks();
export const discardDataTaskPreview = (planId: string) =>
  commands.discardDataTaskPreview(planId);
export const subscribeDataTasks = (
  handler: (snapshot: DataTaskSnapshot) => void
) =>
  listen<DataTaskSnapshot>("data-task-progress", (event) =>
    handler(event.payload)
  );
export function dataTaskErrorMessage(error: unknown): string {
  if (
    typeof error === "object" &&
    error !== null &&
    "message" in error &&
    typeof error.message === "string"
  )
    return error.message;
  return typeof error === "string" ? error : "数据任务请求失败，请重试";
}
