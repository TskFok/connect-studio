import { Channel } from '@tauri-apps/api/core';
import { commands } from '../../../ipc/bindings';

export type SSEStreamEvent =
  | { event: 'open'; status: number }
  | { event: 'chunk'; text: string }
  | { event: 'end' };

export interface SSERequestOptions {
  requestId: string;
  url: string;
  headers: Record<string, string>;
  ignoreTlsCertificateErrors: boolean;
  onEvent: (event: SSEStreamEvent) => void;
}

/**
 * 由 Rust 发出 SSE 请求并按块回传已解码文本。Rust 拒绝跟随重定向，
 * 4xx/5xx 直接以错误结束。返回的 Promise 在收到全部数据后才完成，
 * 用 `cancel_http_request` 按 requestId 中止。
 */
export function openSSERequest({ requestId, url, headers, ignoreTlsCertificateErrors, onEvent }: SSERequestOptions) {
  let ended!: () => void;
  const allReceived = new Promise<void>((resolve) => { ended = resolve; });
  const channel = new Channel<SSEStreamEvent>();
  // 通道消息有序，但不保证先于命令结果到达，以显式的 end 事件为准。
  channel.onmessage = (event) => {
    onEvent(event);
    if (event.event === 'end') ended();
  };
  const request = commands.sseRequest(
    {
      request_id: requestId,
      url,
      headers,
      ignore_tls_certificate_errors: ignoreTlsCertificateErrors,
    },
    channel,
  );
  return Promise.all([request, allReceived]).then(() => undefined);
}
