import { commands } from "../ipc/bindings";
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
