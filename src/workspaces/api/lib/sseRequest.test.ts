import { beforeEach, describe, expect, it, vi } from 'vitest';
import { openSSERequest, type SSEStreamEvent } from './sseRequest';

const tauri = vi.hoisted(() => {
  class Channel<T> {
    onmessage: (message: T) => void = () => undefined;
  }
  return { Channel, invoke: vi.fn() };
});
vi.mock('@tauri-apps/api/core', () => tauri);

describe('openSSERequest', () => {
  beforeEach(() => {
    tauri.invoke.mockReset();
  });

  function start(onEvent = vi.fn()) {
    const promise = openSSERequest({
      requestId: 'req-1',
      url: 'https://stream.example.test/events',
      headers: { 'X-API-Key': 'secret' },
      ignoreTlsCertificateErrors: true,
      onEvent,
    });
    const [command, args] = tauri.invoke.mock.calls[0];
    const channel = args.onEvent as InstanceType<typeof tauri.Channel<SSEStreamEvent>>;
    return { promise, command, args, channel, onEvent };
  }

  it('由 Rust 命令发出请求并按序转发事件', async () => {
    tauri.invoke.mockResolvedValue(undefined);
    const { promise, command, args, channel, onEvent } = start();
    expect(command).toBe('sse_request');
    expect(args.payload).toEqual({
      request_id: 'req-1',
      url: 'https://stream.example.test/events',
      headers: { 'X-API-Key': 'secret' },
      ignore_tls_certificate_errors: true,
    });
    channel.onmessage({ event: 'open', status: 200 });
    channel.onmessage({ event: 'chunk', text: 'data: a\n\n' });
    channel.onmessage({ event: 'end' });
    await promise;
    expect(onEvent.mock.calls.map(([event]) => event.event)).toEqual(['open', 'chunk', 'end']);
  });

  it('命令先于 end 事件返回时继续等待剩余数据', async () => {
    tauri.invoke.mockResolvedValue(undefined);
    const { promise, channel } = start();
    let settled = false;
    void promise.then(() => { settled = true; });
    await Promise.resolve();
    await Promise.resolve();
    expect(settled).toBe(false);
    channel.onmessage({ event: 'end' });
    await promise;
    expect(settled).toBe(true);
  });

  it('命令失败时直接返回 Rust 的错误', async () => {
    tauri.invoke.mockRejectedValue('SSE 请求已阻止重定向（HTTP 307），请直接使用目标地址');
    const { promise } = start();
    await expect(promise).rejects.toBe('SSE 请求已阻止重定向（HTTP 307），请直接使用目标地址');
  });
});
