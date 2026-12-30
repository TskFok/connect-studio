import { Channel } from "@tauri-apps/api/core";
import {
  commands,
  type AiRequestInput_Deserialize as AiRequestInput,
  type AiStreamEvent_Serialize as AiStreamEvent,
  type EsConnectionInput_Deserialize as EsConnectionInput,
  type EsProbe,
  type EsRequestInput_Deserialize as EsRequestInput,
  type EsSshProfileInput_Deserialize as EsSshProfileInput,
} from "../../../ipc/bindings";

import { checkRequestAbort, requestAbortError } from "./request-cancellation";

/** 落盘后请求关闭窗口；仍有数据任务时由 Rust 端保留窗口并返回 false。 */
export async function finishWindowClose(): Promise<boolean> {
  return commands.finishWindowClose();
}

/** 连接与 SSH 通道，不含凭据；首次启动时由 Rust 从旧版数据迁移。 */
export async function loadEsConnections() {
  return commands.loadEsConnections();
}

export async function saveEsConnection(input: EsConnectionInput) {
  return commands.saveEsConnection(input);
}

export async function deleteEsConnection(connectionId: string) {
  await commands.deleteEsConnection(connectionId);
}

export async function markEsConnectionUsed(connectionId: string) {
  await commands.markEsConnectionUsed(connectionId);
}

/** 验证通道，通过后保存；未通过时 `profile` 为空。 */
export async function saveEsSshProfile(input: EsSshProfileInput) {
  return commands.saveEsSshProfile(input);
}

export async function testEsSshProfile(profileId: string) {
  return commands.testEsSshProfile(profileId);
}

export async function deleteEsSshProfile(profileId: string) {
  await commands.deleteEsSshProfile(profileId);
}

/** 是否已为该服务地址保存 AI 的 API Key。 */
export async function getAiApiKeyStatus(baseUrl: string) {
  return commands.getAiApiKeyStatus(baseUrl);
}

export async function saveAiApiKey(apiKey: string, baseUrl: string) {
  await commands.saveAiApiKey(apiKey, baseUrl);
}

export async function deleteAiApiKey() {
  await commands.deleteAiApiKey();
}

export type TauriHttpResponse = {
  ok: boolean;
  status: number;
  statusText: string;
  bodyText: string;
  totalBytes?: number;
  truncated?: boolean;
  errorMessage?: string | null;
  diagnostics?: string[];
};

export type TerminalSshHostSummary = {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  authType: "password" | "key" | "key_password";
  groupId?: string | null;
  isImportant?: boolean;
  createdAt: number;
  updatedAt: number;
};

export type TerminalSshValidationResponse = {
  ok: boolean;
  host: string;
  port: number;
  hostKeySha256?: string | null;
  hostKeyAlgorithm?: string | null;
  needsHostKeyTrust: boolean;
  hostKeyMismatch: boolean;
  errorMessage?: string | null;
  diagnostics: string[];
};

export async function listTerminalSshHosts(): Promise<TerminalSshHostSummary[]> {
  return commands.listConnectionSummaries();
}

export async function validateTerminalSshTunnel(
  terminalSshConnectionId: string,
): Promise<TerminalSshValidationResponse> {
  return commands.validateTerminalSshTunnel(terminalSshConnectionId);
}

export async function trustTerminalSshHostKey(
  terminalSshConnectionId: string,
  expectedHostKeySha256: string,
): Promise<TerminalSshValidationResponse> {
  return commands.trustTerminalSshHostKey(terminalSshConnectionId, expectedHostKeySha256);
}

/** 向已保存的连接发送请求；地址、凭据和 SSH 设置由 Rust 读取。取消只对经 SSH 发送的请求有效。 */
export async function sendEsRequest(
  input: Omit<EsRequestInput, "requestId">,
  signal?: AbortSignal,
): Promise<TauriHttpResponse> {
  checkRequestAbort(signal);
  const requestId = crypto.randomUUID();
  const request = commands.sendEsRequest({ ...input, requestId });
  if (!signal) return request;
  return new Promise<TauriHttpResponse>((resolve, reject) => {
    const onAbort = () => {
      signal.removeEventListener("abort", onAbort);
      void commands.cancelSshHttpRequest(requestId).catch(() => undefined);
      reject(requestAbortError());
    };
    signal.addEventListener("abort", onAbort, { once: true });
    if (signal.aborted) onAbort();
    request.then(resolve, reject).finally(() => signal.removeEventListener("abort", onAbort));
  });
}

/** 用尚未保存的设置请求一个固定的只读接口。 */
export async function probeEsConnection(input: EsConnectionInput, probe: EsProbe): Promise<TauriHttpResponse> {
  return commands.probeEsConnection(input, probe);
}

export async function executeAiHttpRequest(input: AiRequestInput): Promise<TauriHttpResponse> {
  return commands.executeAiHttpRequest(input);
}

export async function openAiHttpStream(input: AiRequestInput, signal?: AbortSignal): Promise<Response> {
  checkRequestAbort(signal);
  const requestId = crypto.randomUUID();
  const channel = new Channel<AiStreamEvent>();
  const encoder = new TextEncoder();
  const queue: Array<{ sequence: number; bytes: Uint8Array }> = [];
  let controller: ReadableStreamDefaultController<Uint8Array>;
  let pendingPull: (() => void) | undefined;
  let headersReceived = false;
  let done = false;
  let closed = false;
  let cancelSent = false;
  let lastSequence = -1;
  let resolveResponse!: (response: Response) => void;
  let rejectResponse!: (reason: unknown) => void;
  const response = new Promise<Response>((resolve, reject) => { resolveResponse = resolve; rejectResponse = reject; });

  function detach() {
    signal?.removeEventListener("abort", onAbort);
    // Channel's native drop sends its end marker and unregisters the callback.
    // Detach the application handler immediately so late events retain no UI state.
    channel.onmessage = () => {};
  }
  function cancelNative() {
    if (cancelSent) return;
    cancelSent = true;
    void commands.cancelAiHttpRequest(requestId).catch(() => undefined);
  }
  function fail(reason: unknown) {
    if (closed) return;
    closed = true;
    queue.length = 0;
    detach();
    rejectResponse(reason);
    controller.error(reason);
    pendingPull?.();
    pendingPull = undefined;
  }
  function onAbort() { cancelNative(); fail(requestAbortError()); }
  function deliver() {
    if (closed) return;
    if (done && queue.length === 0) {
      closed = true;
      controller.close();
      detach();
      pendingPull?.();
      pendingPull = undefined;
      return;
    }
    if (!pendingPull) return;
    const next = queue.shift();
    if (next) {
      controller.enqueue(next.bytes);
      void commands.ackAiStreamChunk(requestId, next.sequence).catch((error) => {
        cancelNative(); fail(error);
      });
    } else return;
    const resolve = pendingPull;
    pendingPull = undefined;
    resolve();
  }
  const body = new ReadableStream<Uint8Array>({
    start(value) { controller = value; },
    pull() { return new Promise<void>((resolve) => { pendingPull = resolve; deliver(); }); },
    cancel() {
      closed = true;
      queue.length = 0;
      detach();
      pendingPull?.();
      pendingPull = undefined;
      cancelNative();
    },
  }, { highWaterMark: 0 });

  channel.onmessage = (event) => {
    if (closed || done || event.requestId !== requestId || event.sequence <= lastSequence) return;
    lastSequence = event.sequence;
    if (event.kind === "headers") {
      if (headersReceived) return;
      headersReceived = true;
      try {
        const status = event.status ?? 200;
        const noBody = [204, 205, 304].includes(status);
        resolveResponse(new Response(noBody ? null : body, {
          status, statusText: event.statusText ?? "", headers: { "Content-Type": "text/event-stream" },
        }));
      } catch (error) { cancelNative(); fail(error); }
    } else if (event.kind === "chunk") {
      const bytes = encoder.encode(event.text ?? "");
      if (!headersReceived || queue.length >= 8 || bytes.byteLength > 8192) {
        cancelNative(); fail(new Error("AI 流式通道超出协议限制。")); return;
      }
      queue.push({ sequence: event.sequence, bytes });
      deliver();
    } else if (event.kind === "done") {
      if (!headersReceived) { fail(new Error("AI 流式通道缺少响应头。")); return; }
      done = true;
      channel.onmessage = () => {};
      deliver();
    } else {
      fail(new Error(event.text || "AI 流式请求失败。"));
    }
  };
  const request = commands.executeAiHttpRequestStream(input, requestId, channel);
  signal?.addEventListener("abort", onAbort, { once: true });
  if (signal?.aborted) onAbort();
  // invoke 可先于 Channel 的异步 IPC 交付完成；终态只由 Channel 事件决定。
  void request.catch(fail);
  return response;
}
