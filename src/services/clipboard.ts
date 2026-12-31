import { commands } from "../ipc/bindings";

/** 由 Rust 在主线程写入系统剪贴板；不依赖用户手势，可在异步操作之后调用。 */
export async function writeText(text: string): Promise<void> {
  await commands.writeClipboardText(text);
}
