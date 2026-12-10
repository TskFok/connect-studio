import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import { useResponseStore } from '../../stores/responseStore';
import { StreamViewer } from './StreamViewer';

const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;

afterEach(() => {
  cleanup();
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
