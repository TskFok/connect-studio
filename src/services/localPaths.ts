import { invoke } from "@tauri-apps/api/core";

/**
 * 选择要由 Rust 读写的本机路径。对话框由 Rust 弹出，选中的路径登记到本次运行的授权表；
 * 读写命令只接受登记过的路径，WebView 无法凭字符串指定任意本机文件。
 * - 保存路径：一次性授权，每次写入前需重新选择；
 * - 打开文件：本次运行内可重复读取；
 * - 目录：本次运行内可读写该目录及其子路径。
 */

export interface LocalFileFilter {
  name: string;
  extensions: string[];
}

export interface PickLocalPathOptions {
  title?: string;
  /** 默认文件名；只取文件名部分。 */
  defaultName?: string;
  filters?: LocalFileFilter[];
}

/** 弹出保存对话框；用户取消时为 null。 */
export function pickSavePath(options: PickLocalPathOptions = {}): Promise<string | null> {
  return invoke<string | null>("local_pick_save_path", { options });
}

/** 弹出打开文件对话框；用户取消时为 null。 */
export function pickOpenFile(
  options: Omit<PickLocalPathOptions, "defaultName"> = {},
): Promise<string | null> {
  return invoke<string | null>("local_pick_open_file", { options });
}

/** 弹出目录对话框；用户取消时为 null。 */
export function pickDirectory(options: { title?: string } = {}): Promise<string | null> {
  return invoke<string | null>("local_pick_directory", { options });
}
