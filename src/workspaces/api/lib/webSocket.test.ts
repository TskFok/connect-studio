import { beforeEach, expect, it, vi } from 'vitest';
import type { WsEvent } from '../../../ipc/bindings';
import { connectWebSocket, formatBinaryMessage } from './webSocket';

const tauri = vi.hoisted(() => {
  class Channel<T> {
    onmessage: (message: T) => void = () => undefined;
  }
  return { Channel, invoke: vi.fn() };
});
vi.mock('@tauri-apps/api/core', () => tauri);

beforeEach(() => {
  tauri.invoke.mockReset();
});

it('把证书设置传给 Rust，并补发监听前到达的事件', async () => {
  let channel!: InstanceType<typeof tauri.Channel<WsEvent>>;
  tauri.invoke.mockImplementationOnce(async (_command, args) => {
    channel = args.onEvent;
    channel.onmessage({ event: 'text', text: 'early' });
    return 7;
  });
  const connection = await connectWebSocket({
    url: 'wss://a.test', headers: { 'X-Token': 'abc' }, ignoreTlsCertificateErrors: true,
  });
  expect(tauri.invoke.mock.calls[0][0]).toBe('ws_connect');
  expect(tauri.invoke.mock.calls[0][1].payload).toEqual({
    url: 'wss://a.test', headers: { 'X-Token': 'abc' }, ignore_tls_certificate_errors: true,
  });

  const events: WsEvent[] = [];
  connection.listen(event => events.push(event));
  channel.onmessage({ event: 'close' });
  expect(events).toEqual([{ event: 'text', text: 'early' }, { event: 'close' }]);

  await connection.send('hi');
  await connection.disconnect();
  expect(tauri.invoke.mock.calls.slice(1).map(([command, args]) => [command, args])).toEqual([
    ['ws_send', { id: 7, text: 'hi' }],
    ['ws_disconnect', { id: 7 }],
  ]);
});

it.each([
  ['可读文本', [...new TextEncoder().encode('中文\n{"a":1}')], '中文\n{"a":1}'],
  ['非 UTF-8 字节', [0xff, 0x0a], 'ff 0a'],
  ['含控制字符', [0x08, 0x41], '08 41'],
  ['空消息', [], ''],
])('二进制消息：%s', (_name, bytes, expected) => {
  expect(formatBinaryMessage(btoa(String.fromCharCode(...bytes)))).toBe(expected);
});
