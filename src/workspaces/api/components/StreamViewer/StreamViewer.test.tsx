import { useErrorLogStore } from '../../stores/errorLogStore';
import { useSettingsStore } from '../../stores/settingsStore';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { useResponseStore } from '../../stores/responseStore';
import { StreamViewer } from './StreamViewer';

const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  useErrorLogStore.getState().clearEntries();
  useSettingsStore.setState({ collectErrorLogs: false });
  useResponseStore.getState().reset();
  if (originalScrollIntoView) {
    HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
  } else {
    Reflect.deleteProperty(HTMLElement.prototype, 'scrollIntoView');
  }
});

it('为流式 JSON 使用随应用主题变化的语法样式', () => {
  HTMLElement.prototype.scrollIntoView = () => {};
  useResponseStore.getState().addStreamMessage({
    direction: 'in',
    timestamp: 0,
    content: '{"message":"stream event","count":42}',
  });

  render(<StreamViewer />);

  expect(screen.getByRole('tree')).toHaveClass('apix-json-container');
  expect(screen.getByText('"stream event"')).toHaveClass('apix-json-string');
  expect(screen.getByText('42')).toHaveClass('apix-json-number');
});

it('零尺寸容器仍能查看最新消息和裁剪提示，避免一次挂载全部历史', () => {
  HTMLElement.prototype.scrollIntoView = () => {};
  for (let i = 0; i < 2002; i++) {
    useResponseStore.getState().addStreamMessage({ direction: 'in', content: `事件 ${i}`, timestamp: i });
  }
  const { container } = render(<StreamViewer />);
  expect(screen.getByText(/已自动裁剪 2 条/)).toBeInTheDocument();
  expect(screen.getByText('事件 2001')).toBeInTheDocument();
  expect(container.querySelectorAll('[data-stream-message]').length).toBeLessThan(50);
});

it('有高度时虚拟列表只渲染可见区域，JSON 可折叠展开', () => {
  HTMLElement.prototype.scrollIntoView = () => {};
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(320);
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(90);
  for (let i = 0; i < 300; i++) {
    useResponseStore.getState().addStreamMessage({
      direction: 'in', content: `{"value":"消息 ${i}","id":9007199254740993}`, timestamp: i,
    });
  }
  const { container } = render(<StreamViewer />);
  const rows = container.querySelectorAll('[data-stream-message]');
  expect(rows.length).toBeGreaterThan(0);
  expect(rows.length).toBeLessThan(50);
  const row = rows[0];
  expect(row).toHaveTextContent('9007199254740993');
  const expander = row.querySelector('[role="button"]')!;
  fireEvent.click(expander);
  expect(row).not.toHaveTextContent('9007199254740993');
  fireEvent.click(expander);
  expect(row).toHaveTextContent('9007199254740993');
});

it('错误日志复制包含详情和脱敏上下文，清空后不可复制', async () => {
  HTMLElement.prototype.scrollIntoView = () => {};
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
  useSettingsStore.setState({ collectErrorLogs: true });
  useErrorLogStore.getState().addEntry({
    source: 'ws', message: '握手失败', detail: 'timeout',
    context: { headers: { Authorization: 'Bearer log-secret' }, resolvedUrl: 'https://example.com?token=token-secret' },
  });
  render(<StreamViewer />);
  fireEvent.mouseDown(screen.getByRole('tab', { name: /错误日志/ }));
  fireEvent.click(screen.getByRole('button', { name: '复制日志' }));
  await waitFor(() => expect(writeText).toHaveBeenCalledOnce());
  const text = writeText.mock.calls[0][0];
  expect(text).toContain('[ws] 握手失败');
  expect(text).toContain('detail: timeout');
  expect(text).toContain('[REDACTED]');
  expect(text).not.toMatch(/log-secret|token-secret/);
  fireEvent.click(screen.getByRole('button', { name: '清空日志' }));
  expect(screen.getByRole('button', { name: '复制日志' })).toBeDisabled();
});
