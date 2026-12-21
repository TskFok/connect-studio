import { invoke } from '@tauri-apps/api/core';

/**
 * 接口工作台的本地文件访问。前端没有文件系统权限：
 * 路径由 Rust 弹出的系统对话框选择，读写也在 Rust 中完成。
 */

export interface FileFilter {
  name: string;
  extensions: string[];
}

interface SaveOptions {
  title?: string;
  defaultName?: string;
  filters?: FileFilter[];
}

/** 弹出保存对话框写入文本，返回保存路径；用户取消时为 null。 */
export function saveTextFile(text: string, options: SaveOptions = {}): Promise<string | null> {
  return invoke('api_save_file', { request: { ...options, text } });
}

/** 弹出保存对话框写入 base64 编码的二进制内容。 */
export function saveBinaryFile(base64: string, options: SaveOptions = {}): Promise<string | null> {
  return invoke('api_save_file', { request: { ...options, base64 } });
}

/** 弹出打开对话框读取 UTF-8 文本；用户取消时为 null。 */
export function openTextFile(options: { title?: string; filters?: FileFilter[] } = {}): Promise<string | null> {
  return invoke('api_open_text_file', { title: options.title ?? null, filters: options.filters ?? [] });
}

/** 选择请求体文件。选中的文件同时获得读取授权。 */
export function pickRequestFiles(multiple: boolean): Promise<string[]> {
  return invoke('api_pick_request_files', { multiple });
}

/** 读取请求体文件；未授权的路径会先由用户在原生对话框中确认。 */
export async function readRequestFile(path: string): Promise<Uint8Array<ArrayBuffer>> {
  return new Uint8Array(await invoke<ArrayBuffer>('api_read_request_file', { path }));
}
