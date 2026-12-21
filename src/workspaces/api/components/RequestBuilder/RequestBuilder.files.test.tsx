// @vitest-environment happy-dom
import { readFileSync } from 'node:fs';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { useRequestStore } from '../../stores/requestStore';
import { RequestBuilder } from './RequestBuilder';

type Selection = string[];
const picker = vi.hoisted(() => ({
  pick: vi.fn<(multiple: boolean) => Promise<string[]>>(),
  message: vi.fn().mockResolvedValue(undefined),
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ message: picker.message }));
vi.mock('../../lib/localFiles', () => ({ pickRequestFiles: picker.pick }));

const noop = () => {};
const state = useRequestStore.getState;

function renderBody(type: 'form-data' | 'binary') {
  render(
    <div className="api-workspace-root">
      <RequestBuilder
        onSendHttp={noop} onConnectWs={noop} onDisconnectWs={noop}
        onConnectSse={noop} onDisconnectSse={noop} wsConnected={false} sseConnected={false}
      />
    </div>
  );
  fireEvent.click(screen.getByRole('button', { name: 'Body' }));
  fireEvent.click(screen.getByLabelText(type));
  if (type === 'form-data') fireEvent.click(screen.getByRole('button', { name: 'File' }));
}

function openFileModal() {
  renderBody('form-data');
  fireEvent.click(screen.getByText('点击选择文件'));
  return within(screen.getByRole('dialog'));
}

function localButton() {
  return screen.getByRole('button', { name: /从本机选择文件/ });
}

function binaryButton() {
  return screen.getByRole('button', { name: '选择文件' });
}

async function choose(button: HTMLElement, result: Selection | Error) {
  if (result instanceof Error) picker.pick.mockRejectedValueOnce(result);
  else picker.pick.mockResolvedValueOnce(result);
  await act(async () => { fireEvent.click(button); });
}

function pendingSelection(button: HTMLElement) {
  let finish!: (result: Selection) => void;
  picker.pick.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  fireEvent.click(button);
  return async (result: Selection) => {
    await act(async () => { finish(result); });
  };
}

beforeEach(async () => {
  picker.pick.mockReset();
  picker.message.mockClear();
  await state().newRequest();
});

describe('Body 文件选择', () => {
  it.each(['light', 'dark'])('%s 主题下文件弹窗固定覆盖视口，文件按钮可点击', (theme) => {
    const css = (path: string) => readFileSync('src/' + path + '.css', 'utf8');
    const style = document.createElement('style');
    style.textContent = [
      css('styles/main').replace('@import "./tokens.css";', css('styles/tokens')),
      css('workspaces/api/styles/tokens'),
      css('workspaces/api/styles/api-workspace'),
      css('workspaces/api/components/Modal/Modal'),
      css('workspaces/api/components/FileSelectModal/FileSelectModal'),
    ].join('\n');
    document.head.append(style);
    document.documentElement.dataset.theme = theme;
    try {
      openFileModal();
      const dialog = screen.getByRole('dialog');
      const overlay = getComputedStyle(dialog.closest('.file-select-overlay')!);
      expect(overlay.position).toBe('fixed');
      expect(overlay.inset).toMatch(/^0(px)?$/);
      expect(overlay.display).toBe('flex');
      expect(overlay.zIndex).toBe('1000');
      expect(overlay.alignItems).toBe('center');
      expect(overlay.justifyContent).toBe('center');
      const tokens = getComputedStyle(document.documentElement);
      const token = (name: string) => tokens.getPropertyValue(name).trim().toLowerCase();
      expect(token('--overlay')).not.toBe('');
      expect(token('--surface')).not.toBe('');
      expect(overlay.backgroundColor.toLowerCase()).toBe(token('--overlay'));
      expect(getComputedStyle(dialog).backgroundColor.toLowerCase()).toBe(token('--surface'));
      expect(getComputedStyle(localButton()).cursor).toBe('pointer');
      fireEvent.click(dialog.parentElement!);
      expect(screen.queryByRole('dialog')).toBeNull();
      fireEvent.click(screen.getByLabelText('binary'));
      const button = getComputedStyle(binaryButton());
      expect(button.cursor).toBe('pointer');
      expect(button.pointerEvents).not.toBe('none');
      expect(button.borderTopStyle).toBe('solid');
      expect(button.flexShrink).toBe('0');
    } finally {
      style.remove();
      document.documentElement.removeAttribute('data-theme');
    }
  });

  it.each(['Enter', ' '])('按 %j 打开并聚焦本机选择按钮，Esc 关闭并归还焦点', (key) => {
    renderBody('form-data');
    const trigger = screen.getByRole('button', { name: '点击选择文件' });
    trigger.focus();
    fireEvent.keyDown(trigger, { key });
    expect(screen.getByRole('dialog', { name: '选择文件' })).toBeInTheDocument();
    expect(localButton()).toHaveFocus();
    fireEvent.keyDown(localButton(), { key: 'Tab' });
    const close = screen.getByRole('button', { name: '关闭' });
    expect(close).toHaveFocus();
    fireEvent.keyDown(close, { key: 'Tab', shiftKey: true });
    expect(localButton()).toHaveFocus();
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it('多选以完整路径去重，支持追加、弹窗删除、行内删除和清空', async () => {
    const modal = openFileModal();
    await choose(localButton(), ['/a/a.txt', 'C:\\b.txt', '/a/a.txt']);
    expect(picker.pick).toHaveBeenCalledWith(true);
    await choose(localButton(), ['/a/a.txt', '/b/a.txt']);
    expect(state().bodyFormFields[0].files).toEqual([
      { path: '/a/a.txt', name: 'a.txt' },
      { path: 'C:\\b.txt', name: 'b.txt' },
      { path: '/b/a.txt', name: 'a.txt' },
    ]);
    fireEvent.click(modal.getByRole('button', { name: '删除 b.txt' }));
    expect(modal.queryByText('b.txt')).toBeNull();
    fireEvent.click(modal.getByRole('button', { name: '关闭' }));
    const remove = screen.getAllByRole('button', { name: '删除 a.txt' })[0];
    fireEvent.keyDown(remove, { key: 'Enter' });
    fireEvent.click(remove);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(state().bodyFormFields[0].files).toEqual([{ path: '/b/a.txt', name: 'a.txt' }]);
    fireEvent.click(screen.getByText('a.txt'));
    fireEvent.click(screen.getByRole('button', { name: '清除全部' }));
    expect(screen.getByText('未选择文件')).toBeInTheDocument();
    expect(state().bodyFormFields[0].files).toEqual([]);
  });

  it('本机选择取消或失败时保留原文件，仍能重试', async () => {
    const modal = openFileModal();
    await choose(localButton(), ['/a.txt']);
    await choose(localButton(), []);
    expect(picker.message).not.toHaveBeenCalled();
    await choose(localButton(), new Error('权限不足'));
    expect(picker.message).toHaveBeenCalledWith(expect.stringContaining('权限不足'), expect.objectContaining({ kind: 'error' }));
    expect(modal.getByText('a.txt')).toBeInTheDocument();
    await choose(localButton(), ['/b.txt']);
    expect(modal.getByText('b.txt')).toBeInTheDocument();
  });

  it('等待本机选择时保留最新表单、已有文件和其他字段', async () => {
    openFileModal();
    const finish = pendingSelection(localButton());
    act(() => {
      const [field] = state().bodyFormFields;
      state().setBodyFormFields([
        { ...field, description: '更新', files: [{ path: '/old', name: 'old' }] },
        { key: 'extra', value: 'keep', description: '' },
      ]);
    });
    await finish(['/new']);
    expect(state().bodyFormFields).toMatchObject([
      { description: '更新', files: [{ path: '/old' }, { path: '/new' }] },
      { key: 'extra', value: 'keep' },
    ]);
  });

  it('兼容旧版 filePath，重复点击仅打开一次，并保留自定义文件名', async () => {
    state().setBodyFormFields([
      { type: 'file', key: 'file', value: '原名', filePath: '/legacy', description: '' },
    ]);
    renderBody('form-data');
    fireEvent.click(screen.getByText('原名'));
    const finish = pendingSelection(localButton());
    fireEvent.click(localButton());
    expect(picker.pick).toHaveBeenCalledTimes(1);
    await finish(['/legacy', '/new']);
    expect(state().bodyFormFields[0].files).toEqual([
      { path: '/legacy', name: '原名' },
      { path: '/new', name: 'new' },
    ]);
    expect(state().bodyFormFields[0].filePath).toBeUndefined();
  });

  it('删除目标行后不把文件追加到前移的同名字段', async () => {
    renderBody('form-data');
    act(() => {
      const [field] = state().bodyFormFields;
      state().setBodyFormFields([field, { ...field, description: '另一行' }]);
    });
    fireEvent.click(screen.getAllByText('点击选择文件')[0]);
    const finish = pendingSelection(localButton());
    act(() => state().removeBodyFormField(0));
    await finish(['/late']);
    expect(state().bodyFormFields[0].files).toEqual([]);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('切换到含同名文件字段的请求时关闭弹窗并丢弃旧结果', async () => {
    openFileModal();
    const finish = pendingSelection(localButton());
    await act(() => state().loadFrom({
      protocol: 'http', url: 'https://example.com/other', body: state().getBodyForStorage(),
    }));
    await finish(['/late']);
    expect(state().bodyFormFields[0].files).toEqual([]);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it.each(['移除', '切换为文本', '关闭弹窗'])('%s后忽略迟到的文件选择结果', async (change) => {
    openFileModal();
    const finish = pendingSelection(localButton());
    if (change === '关闭弹窗') fireEvent.keyDown(document, { key: 'Escape' });
    else act(() => {
      state().setBodyFormFields(change === '移除' ? [] : [{ key: 'text', type: 'text', value: 'keep', description: '' }]);
    });
    const fields = state().bodyFormFields;
    await finish(['/late']);
    expect(state().bodyFormFields).toBe(fields);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('binary 单选取首个结果，取消或失败保留路径，允许重试', async () => {
    renderBody('binary');
    const input = screen.getByPlaceholderText('选择文件或输入路径');
    await choose(binaryButton(), ['/one']);
    expect(picker.pick).toHaveBeenCalledWith(false);
    expect(input).toHaveValue('/one');
    await choose(binaryButton(), ['/two', '/ignored']);
    expect(input).toHaveValue('/two');
    expect(state().binaryPath).toBe('/two');
    await choose(binaryButton(), []);
    expect(picker.message).not.toHaveBeenCalled();
    await choose(binaryButton(), new Error('打开失败'));
    expect(picker.message).toHaveBeenCalledWith(expect.stringContaining('打开失败'), expect.objectContaining({ kind: 'error' }));
    expect(input).toHaveValue('/two');
    await choose(binaryButton(), ['/three']);
    expect(input).toHaveValue('/three');
  });

  it('binary 选择返回时不覆盖手动编辑的路径或其他 Body 类型', async () => {
    renderBody('binary');
    const finish = pendingSelection(binaryButton());
    fireEvent.change(screen.getByPlaceholderText('选择文件或输入路径'), { target: { value: '/manual' } });
    await finish(['/late']);
    expect(state().binaryPath).toBe('/manual');
    const finishAgain = pendingSelection(binaryButton());
    fireEvent.click(screen.getByLabelText('raw'));
    await finishAgain(['/other']);
    expect(state().binaryPath).toBe('/manual');
  });
});
