import { Channel } from '@tauri-apps/api/core';
import { commands, type WsEvent } from '../../../ipc/bindings';

export interface WebSocketOptions {
  url: string;
  headers: Record<string, string>;
  ignoreTlsCertificateErrors: boolean;
}

export interface WebSocketConnection {
  /** 开始接收事件；握手后、监听前到达的事件会先行补发。 */
  listen: (onEvent: (event: WsEvent) => void) => void;
  send: (text: string) => Promise<void>;
  disconnect: () => Promise<void>;
}

/** 由 Rust 建立 WebSocket 连接，握手成功后返回。 */
export async function connectWebSocket(
  { url, headers, ignoreTlsCertificateErrors }: WebSocketOptions,
): Promise<WebSocketConnection> {
  const pending: WsEvent[] = [];
  let receive = (event: WsEvent) => { pending.push(event); };
  const channel = new Channel<WsEvent>();
  // 通道消息可能先于命令结果到达。
  channel.onmessage = (event) => receive(event);
  const id = await commands.wsConnect(
    { url, headers, ignore_tls_certificate_errors: ignoreTlsCertificateErrors },
    channel,
  );
  return {
    listen: (onEvent) => {
      receive = onEvent;
      pending.splice(0).forEach(onEvent);
    },
    send: async (text) => { await commands.wsSend(id, text); },
    disconnect: async () => { await commands.wsDisconnect(id); },
  };
}

/** 二进制消息是可读的 UTF-8 文本时按文本展示，否则展示十六进制。 */
export function formatBinaryMessage(base64: string): string {
  const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
  try {
    const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    // 除制表符和换行外的控制字符说明内容不是文本。
    if (!/[^\P{Cc}\t\r\n]/u.test(text)) return text;
  } catch {
    // 不是 UTF-8 文本。
  }
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join(' ');
}
