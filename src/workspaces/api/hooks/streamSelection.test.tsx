import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useRequestStore } from '../stores/requestStore';
import { useResponseStore } from '../stores/responseStore';
import { useSettingsStore } from '../stores/settingsStore';
import { useWebSocket } from './useWebSocket';
import { useSSE } from './useSSE';
import type { SSERequestOptions, SSEStreamEvent } from '../lib/sseRequest';
import type { WsEvent } from '../../../ipc/bindings';

const mocks = vi.hoisted(() => ({
  updateFavorite: vi.fn(), appendErrorLog: vi.fn(), cancelHttpRequest: vi.fn(),
  connect: vi.fn(), openSSERequest: vi.fn(), addHistory: vi.fn(), updateHistory: vi.fn(),
}));
vi.mock('../lib/webSocket', async (importOriginal) => ({
  ...await importOriginal<typeof import('../lib/webSocket')>(),
  connectWebSocket: mocks.connect,
}));
vi.mock('../lib/sseRequest', () => ({ openSSERequest: mocks.openSSERequest }));
vi.mock('../lib/http', async (importOriginal) => ({
  ...await importOriginal<typeof import('../lib/http')>(),
  cancelHttpRequest: mocks.cancelHttpRequest,
}));

/** 模拟 Rust 端的 SSE 命令：按 requestId 登记，取消时以 Rust 的取消错误结束。 */
function sseStream() {
  let options!: SSERequestOptions;
  let resolve!: () => void;
  let reject!: (reason: unknown) => void;
  mocks.openSSERequest.mockImplementationOnce((opts: SSERequestOptions) => {
    options = opts;
    return new Promise<void>((done, fail) => { resolve = done; reject = fail; });
  });
  return {
    get requestId() { return options.requestId; },
    emit: (event: SSEStreamEvent) => options.onEvent(event),
    end: () => { options.onEvent({ event: 'end' }); resolve(); },
    fail: (reason: unknown) => reject(reason),
  };
}
vi.mock('../lib/errorLog', () => ({ appendErrorLog: mocks.appendErrorLog }));
vi.mock('../lib/db', () => ({
  updateApiEndpoint: vi.fn(), updateProject: vi.fn(),
  getFavoriteById: vi.fn(), updateFavorite: mocks.updateFavorite,
  addHistory: mocks.addHistory, updateHistory: mocks.updateHistory, getHistoryById: vi.fn(),
}));

beforeEach(() => {
  vi.clearAllMocks();
  mocks.cancelHttpRequest.mockResolvedValue(true);
});
afterEach(() => {
  useResponseStore.getState().reset();
  useSettingsStore.setState(useSettingsStore.getInitialState());
  vi.useRealTimers();
});

describe('流式请求切换', () => {
  it('切换到另一条 WS 历史后，旧连接不能追加消息或覆盖新记录', async () => {
    await useRequestStore.getState().loadFrom({ protocol: 'ws', url: 'wss://a.test' });
    let receive!: (event: WsEvent) => void;
    const disconnect = vi.fn().mockResolvedValue(undefined);
    mocks.connect.mockResolvedValue({ disconnect, listen: (fn: typeof receive) => { receive = fn; } });
    const { result } = renderHook(useWebSocket);
    await act(() => result.current.connect());
    await act(() => useRequestStore.getState().loadFrom({
      protocol: 'ws', url: 'wss://b.test', source: { kind: 'history', id: 2 },
    }));
    act(() => receive({ event: 'text', text: 'old' }));
    expect(useResponseStore.getState().stream.messages).toEqual([]);
    expect(disconnect).toHaveBeenCalledOnce();
    expect(mocks.updateHistory).not.toHaveBeenCalled();
    expect(mocks.addHistory.mock.calls[0][2]).toBe('wss://a.test');
  });

  it('切换 SSE 收藏后中止旧请求，并忽略迟到的响应', async () => {
    await useRequestStore.getState().loadFrom({ protocol: 'sse', url: 'https://a.test' });
    const stream = sseStream();
    const { result } = renderHook(useSSE);
    let pending!: Promise<void>;
    await act(async () => { pending = result.current.connect(); });
    await act(() => useRequestStore.getState().loadFrom({
      protocol: 'sse', url: 'https://b.test', source: { kind: 'favorite', id: 3 },
    }));
    expect(mocks.cancelHttpRequest).toHaveBeenCalledWith(stream.requestId);
    await act(async () => {
      stream.emit({ event: 'open', status: 200 });
      stream.emit({ event: 'chunk', text: 'data: old\n\n' });
      stream.end();
      await pending;
    });
    expect(useResponseStore.getState().stream).toEqual({ connected: false, loading: false, messages: [], droppedCount: 0 });
  });
});

it('WS 传递已解析的握手头，Close 同步清除连接和计时器并只保存一次', async () => {
  vi.useFakeTimers();
  const headers = [{ key: 'Authorization', value: 'Bearer {{token}}', description: '' }];
  await useRequestStore.getState().loadFrom({
    protocol: 'ws', url: 'wss://a.test', headers: JSON.stringify(headers),
    source: { kind: 'project', projectId: 1, moduleId: 1, endpointId: 1,
      globalConfig: { headers: [], variables: [{ key: 'token', value: 'abc', description: '' }] } },
  });
  let receive!: (event: WsEvent) => void;
  const send = vi.fn();
  const close = vi.fn().mockResolvedValue(undefined);
  mocks.connect.mockResolvedValue({ send, disconnect: close, listen: (fn: typeof receive) => { receive = fn; } });
  const { result } = renderHook(useWebSocket);
  const timers = vi.getTimerCount();
  await act(() => result.current.connect());
  expect(mocks.connect).toHaveBeenCalledWith({
    url: 'wss://a.test', headers: { Authorization: 'Bearer abc' }, ignoreTlsCertificateErrors: false,
  });
  expect(vi.getTimerCount()).toBe(timers + 1);
  await act(async () => {
    receive({ event: 'close' });
    receive({ event: 'text', text: 'late' });
    await result.current.send('late');
    await result.current.disconnect();
  });
  expect(useResponseStore.getState().stream).toMatchObject({ connected: false, loading: false, messages: [] });
  expect(send).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(timers);
  expect(mocks.addHistory).toHaveBeenCalledOnce();
});

async function openWs() {
  await useRequestStore.getState().loadFrom({ protocol: 'ws', url: 'wss://a.test' });
  let receive!: (event: WsEvent) => void;
  mocks.connect.mockResolvedValue({
    disconnect: vi.fn().mockResolvedValue(undefined), listen: (fn: typeof receive) => { receive = fn; },
  });
  const { result } = renderHook(useWebSocket);
  await act(() => result.current.connect());
  return { result, receive };
}

it('WS 按原文展示文本和二进制消息，Ping/Pong 不进入消息列表', async () => {
  const { result, receive } = await openWs();
  act(() => {
    receive({ event: 'text', text: '{"a":1}' });
    receive({ event: 'heartbeat' });
    receive({ event: 'binary', base64: btoa('ok') });
    receive({ event: 'binary', base64: '/wA=' });
  });
  expect(useResponseStore.getState().stream.messages.map(m => [m.direction, m.event, m.content])).toEqual([
    ['in', undefined, '{"a":1}'],
    ['in', 'Binary', 'ok'],
    ['in', 'Binary', 'ff 00'],
  ]);
  await act(() => result.current.disconnect());
});

it('WS Ping/Pong 仍算连接活动，不会触发空闲超时', async () => {
  vi.useFakeTimers();
  useSettingsStore.setState({ idleTimeoutMs: 60_000 });
  const { receive } = await openWs();
  await act(() => vi.advanceTimersByTimeAsync(50_000));
  receive({ event: 'heartbeat' });
  await act(() => vi.advanceTimersByTimeAsync(50_000));
  expect(useResponseStore.getState().stream.connected).toBe(true);
  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(useResponseStore.getState().stream.connected).toBe(false);
});

it('WS 异常断开时结束连接并显示错误，不当作收到的消息', async () => {
  const { receive } = await openWs();
  await act(async () => receive({ event: 'error', message: 'connection reset' }));
  expect(useResponseStore.getState().stream).toMatchObject({
    connected: false, error: 'connection reset', messages: [],
  });
  expect(mocks.appendErrorLog).toHaveBeenCalledOnce();
});

it('WS 连接时使用当前的忽略证书设置', async () => {
  useSettingsStore.setState({ ignoreTlsCertificateErrors: true });
  const { result } = await openWs();
  expect(mocks.connect).toHaveBeenCalledWith(expect.objectContaining({ ignoreTlsCertificateErrors: true }));
  await act(() => result.current.disconnect());
});

it('WS 切换历史前冻结原历史、备注和表单，断开只回写原记录', async () => {
  await useRequestStore.getState().loadFrom({
    protocol: 'ws', url: 'wss://one.test?a=1&a=2', endpointRemark: '原历史',
    source: { kind: 'history', id: 10 }, headers: '{"X-First":"1"}',
  });
  const { getHeadersForStorage, getParamsForStorage } = useRequestStore.getState();
  const headers = getHeadersForStorage(), params = getParamsForStorage();
  mocks.connect.mockResolvedValue({ listen: vi.fn(), disconnect: vi.fn().mockResolvedValue(undefined) });
  const { result } = renderHook(useWebSocket);
  await act(() => result.current.connect());
  await act(() => useRequestStore.getState().loadFrom({
    protocol: 'ws', url: 'wss://two.test', endpointRemark: '新历史', source: { kind: 'history', id: 20 },
  }));
  await act(() => result.current.disconnect());
  expect(mocks.updateHistory).toHaveBeenCalledExactlyOnceWith(
    10, 'ws', null, 'wss://one.test', headers, params, null, undefined, expect.any(Number), undefined, undefined, '原历史');
});

it('SSE 切换收藏后立即停止旧会话并保存连接时的收藏内容', async () => {
  await useRequestStore.getState().loadFrom({
    protocol: 'sse', url: 'https://first.test?flag&x=', endpointRemark: '原收藏',
    source: { kind: 'favorite', id: 8 }, headers: '{"X-First":"1"}',
  });
  const original = useRequestStore.getState();
  const headers = original.getHeadersForStorage(), params = original.getParamsForStorage();
  const stream = sseStream();
  const { result } = renderHook(useSSE);
  let pending!: Promise<void>;
  await act(async () => { pending = result.current.connect(); });
  act(() => stream.emit({ event: 'open', status: 200 }));
  expect(useResponseStore.getState().stream.connected).toBe(true);
  await act(() => original.loadFrom({
    protocol: 'sse', url: 'https://next.test', source: { kind: 'favorite', id: 9 },
  }));
  await act(async () => {
    await result.current.disconnect();
    stream.fail('Request cancelled');
    await pending;
  });
  expect(mocks.updateFavorite).toHaveBeenCalledExactlyOnceWith(
    8, '原收藏', 'sse', null, 'https://first.test', headers, params, null);
  expect(mocks.addHistory).toHaveBeenCalledOnce();
  expect(mocks.appendErrorLog).not.toHaveBeenCalled();
});

it.each([new Error('Request cancelled'), 'Request cancelled', new DOMException('abort', 'AbortError')])(
  '插件取消 %s 不记录错误且正常持久化', async error => {
    await useRequestStore.getState().loadFrom({ protocol: 'sse', url: 'https://a.test' });
    mocks.openSSERequest.mockRejectedValueOnce(error);
    const { result } = renderHook(useSSE);
    await act(() => result.current.connect());
    expect(useResponseStore.getState().stream).toMatchObject({ connected: false, loading: false, error: undefined });
    expect(mocks.appendErrorLog).not.toHaveBeenCalled();
    expect(mocks.addHistory).toHaveBeenCalledOnce();
  }
);

it('同一视图重连后，迟到的 WS 握手不能接管新连接', async () => {
  await useRequestStore.getState().loadFrom({ protocol: 'ws', url: 'wss://a.test' });
  let resolve!: (ws: unknown) => void;
  const old = { disconnect: vi.fn(), listen: vi.fn() };
  const latest = { disconnect: vi.fn().mockResolvedValue(undefined), listen: vi.fn(), send: vi.fn() };
  mocks.connect.mockReturnValueOnce(new Promise(done => { resolve = done; })).mockResolvedValueOnce(latest);
  const { result } = renderHook(useWebSocket);
  let pending!: Promise<void>;
  await act(async () => { pending = result.current.connect(); });
  await act(() => result.current.connect());
  expect(mocks.connect).toHaveBeenLastCalledWith(expect.objectContaining({ url: 'wss://a.test' }));
  await act(async () => { resolve(old); await pending; await result.current.send('ok'); });
  expect(old.disconnect).toHaveBeenCalledOnce();
  expect(old.listen).not.toHaveBeenCalled();
  expect(latest.send).toHaveBeenCalledWith('ok');
  await act(() => result.current.disconnect());
});

it('SSE 重连时，旧请求的迟到错误不影响新流，主动断开释放挂起的读取', async () => {
  await useRequestStore.getState().loadFrom({ protocol: 'sse', url: 'https://a.test' });
  const stale = sseStream();
  const latest = sseStream();
  const { result } = renderHook(useSSE);
  let first!: Promise<void>, second!: Promise<void>;
  await act(async () => { first = result.current.connect(); });
  await act(async () => { second = result.current.connect(); });
  act(() => latest.emit({ event: 'open', status: 200 }));
  await act(async () => { stale.fail(new Error('stale')); await first; });
  expect(useResponseStore.getState().stream.connected).toBe(true);
  mocks.cancelHttpRequest.mockImplementationOnce(async (id: string) => {
    if (id === latest.requestId) latest.fail('Request cancelled');
    return true;
  });
  await act(async () => { await result.current.disconnect(); await second; });
  expect(mocks.cancelHttpRequest).toHaveBeenLastCalledWith(latest.requestId);
  expect(mocks.appendErrorLog).not.toHaveBeenCalled();
  expect(mocks.addHistory).toHaveBeenCalledTimes(2);
});
