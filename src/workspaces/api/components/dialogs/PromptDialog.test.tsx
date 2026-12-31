import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiDialogContext } from './ApiDialog';
import { PromptDialog } from './PromptDialog';

function renderPrompt(multiline = false) {
  const onClose = vi.fn();
  const onConfirm = vi.fn();
  const closers = new Set<() => void>();
  const page = (open: boolean) => (
    <ApiDialogContext.Provider value={closers}>
      <PromptDialog {...{ open, multiline, onClose, onConfirm }} title="新建项目" placeholder="项目名称" />
    </ApiDialogContext.Provider>
  );
  const view = render(page(true));
  return { onClose, onConfirm, closers, setOpen: (open: boolean) => view.rerender(page(open)) };
}

describe('PromptDialog', () => {
  it('打开后聚焦输入框，按 Escape 关闭且不提交', () => {
    const { onClose, onConfirm } = renderPrompt();
    expect(screen.getByPlaceholderText('项目名称')).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onConfirm).not.toHaveBeenCalled();
  });

  it('单行输入按 Enter 提交去除首尾空白的内容并关闭', () => {
    const { onClose, onConfirm } = renderPrompt();
    const input = screen.getByPlaceholderText('项目名称');
    fireEvent.change(input, { target: { value: '  订单  ' } });
    fireEvent.keyDown(input, { key: 'Enter', keyCode: 229 });
    expect(onConfirm).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(onConfirm).toHaveBeenCalledExactlyOnceWith('订单');
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('多行输入按 Enter 换行，只能用按钮提交', () => {
    const { onConfirm } = renderPrompt(true);
    const input = screen.getByPlaceholderText('项目名称');
    expect(fireEvent.keyDown(input, { key: 'Enter' })).toBe(true);
    expect(onConfirm).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '确定' }));
    expect(onConfirm).toHaveBeenCalledOnce();
  });

  it('打开期间登记关闭函数，关闭后注销', () => {
    const { closers, onClose, setOpen } = renderPrompt();
    expect(closers.size).toBe(1);
    closers.forEach((close) => close());
    expect(onClose).toHaveBeenCalledOnce();
    setOpen(false);
    expect(closers.size).toBe(0);
  });
});
