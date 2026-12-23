import { commands, type StartupFailure } from "../ipc/bindings";
import type { AppInfo } from "../types";

/**
 * Thin Tauri IPC bridge stub.
 * Future SSH / database / HTTP commands will be exposed here.
 */
export async function getAppInfo(): Promise<AppInfo | null> {
  if (!("__TAURI_INTERNALS__" in window)) {
    return null;
  }
  try {
    return await commands.getAppInfo();
  } catch {
    return null;
  }
}

/** 本次启动中未能初始化的工作台。查询失败时按正常启动处理，由各工作台自行报告错误。 */
export async function getStartupFailures(): Promise<StartupFailure[]> {
  if (!("__TAURI_INTERNALS__" in window)) return [];
  try {
    return await commands.getStartupFailures();
  } catch (error) {
    console.error("读取启动状态失败：", error);
    return [];
  }
}
