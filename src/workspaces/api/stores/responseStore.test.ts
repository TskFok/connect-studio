import { afterEach, expect, it } from 'vitest';
import { useResponseStore } from './responseStore';

const store = useResponseStore.getState();
afterEach(() => store.reset());

function message(index: number) {
  return { direction: 'in' as const, timestamp: index, content: String(index) };
}

it('保留最新 2000 条消息并累计裁剪数，清空后重新计数', () => {
  for (let i = 0; i < 2003; i++) store.addStreamMessage(message(i));
  const { messages, droppedCount } = useResponseStore.getState().stream;
  expect(messages).toHaveLength(2000);
  expect(messages[0].content).toBe('3');
  expect(messages.at(-1)?.content).toBe('2002');
  expect(droppedCount).toBe(3);
  store.clearStreamMessages();
  expect(useResponseStore.getState().stream).toMatchObject({ messages: [], droppedCount: 0 });
  store.addStreamMessage(message(0));
  expect(useResponseStore.getState().stream.droppedCount).toBe(0);
});

it('批量替换也限制容量，切换请求时同步重置消息和裁剪数', () => {
  store.setStreamState({ messages: Array.from({ length: 2001 }, (_, i) => ({ ...message(i), id: String(i) })) });
  expect(useResponseStore.getState().stream.messages[0].content).toBe('1');
  expect(useResponseStore.getState().stream.droppedCount).toBe(1);
  store.reset('stream');
  expect(useResponseStore.getState().stream).toMatchObject({ messages: [], droppedCount: 0 });
});
