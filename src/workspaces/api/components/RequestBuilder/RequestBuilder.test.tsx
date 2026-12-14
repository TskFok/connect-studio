import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { RequestBuilder } from './RequestBuilder';
import { useRequestStore } from '../../stores/requestStore';

vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn(),
}));

const noop = () => {};

describe('RequestBuilder', () => {
  beforeEach(async () => {
    await useRequestStore.getState().newRequest();
    useRequestStore.getState().setUrl('https://example.com/api');
  });

  it('复制 cURL 为图标按钮，保留无障碍名称', () => {
    const { container } = render(
      <RequestBuilder
        onSendHttp={noop}
        onConnectWs={noop}
        onDisconnectWs={noop}
        onConnectSse={noop}
        onDisconnectSse={noop}
        wsConnected={false}
        sseConnected={false}
      />
    );

    const btn = screen.getByRole('button', { name: '复制为 cURL 命令' });
    expect(btn).toBeInTheDocument();
    expect(container.querySelector('.request-copy-curl-icon-svg')).toBeInTheDocument();
    expect(btn.textContent?.trim()).toBe('');
  });

  it('地址栏编辑中保留原始输入，失焦后再同步规范展示', () => {
    render(
      <RequestBuilder
        onSendHttp={noop}
        onConnectWs={noop}
        onDisconnectWs={noop}
        onConnectSse={noop}
        onDisconnectSse={noop}
        wsConnected={false}
        sseConnected={false}
      />
    );

    const input = screen.getByPlaceholderText('https://api.example.com/...') as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'HTTPS://EXAMPLE.COM/Path?A=1&B=' } });
    expect(input.value).toBe('HTTPS://EXAMPLE.COM/Path?A=1&B=');
    fireEvent.blur(input);
    expect(input.value).toBe('https://example.com/Path?A=1&B=');
  });

  it('Raw Body 禁用 WebKit 文本替换以保留 ASCII 双引号', () => {
    render(
      <RequestBuilder
        onSendHttp={noop}
        onConnectWs={noop}
        onDisconnectWs={noop}
        onConnectSse={noop}
        onDisconnectSse={noop}
        wsConnected={false}
        sseConnected={false}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: 'Body' }));
    fireEvent.click(screen.getByLabelText('raw'));

    expect(screen.getByPlaceholderText('{"key": "value"}')).toHaveAttribute(
      'spellcheck',
      'false'
    );
  });

  it('从弹窗导入 a=1&b=1 格式数据到 Body 表格且不切换 Body 类型', () => {
    render(
      <RequestBuilder
        onSendHttp={noop}
        onConnectWs={noop}
        onDisconnectWs={noop}
        onConnectSse={noop}
        onDisconnectSse={noop}
        wsConnected={false}
        sseConnected={false}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: 'Body' }));
    fireEvent.click(screen.getByRole('button', { name: '导入' }));

    const input = screen.getByPlaceholderText(/a=1&b=1/);
    fireEvent.change(input, { target: { value: 'a=1&b=1' } });
    fireEvent.click(screen.getByRole('button', { name: '填充 Body' }));

    expect(screen.getByLabelText('form-data')).toBeChecked();
    expect(screen.getByDisplayValue('a')).toBeInTheDocument();
    expect(screen.getByDisplayValue('b')).toBeInTheDocument();
    expect(screen.getAllByDisplayValue('1')).toHaveLength(2);
  });

  it.each(['form-data', 'x-www-form-urlencoded'] as const)(
    '从多行弹窗导入冒号格式到 %s 并保留当前 Body 类型',
    (bodyType) => {
      useRequestStore.getState().setBodyType(bodyType);
      render(
        <RequestBuilder
          onSendHttp={noop}
          onConnectWs={noop}
          onDisconnectWs={noop}
          onConnectSse={noop}
          onDisconnectSse={noop}
          wsConnected={false}
          sseConnected={false}
        />
      );

      fireEvent.click(screen.getByRole('button', { name: 'Body' }));
      fireEvent.click(screen.getByRole('button', { name: '导入' }));

      const input = screen.getByPlaceholderText(/a=1&b=1/);
      expect(input.tagName).toBe('TEXTAREA');
      fireEvent.change(input, {
        target: { value: 'order_tag: cart\nsample_goods[0][sku_id]: 100452\ntoken: demo+token==' },
      });
      fireEvent.click(screen.getByRole('button', { name: '填充 Body' }));

      expect(screen.getByLabelText(bodyType)).toBeChecked();
      expect(screen.getByDisplayValue('sample_goods[0][sku_id]')).toBeInTheDocument();
      expect(screen.getByDisplayValue('100452')).toBeInTheDocument();
      expect(screen.getByDisplayValue('demo+token==')).toBeInTheDocument();
      expect(useRequestStore.getState().bodyFormFields).toEqual([
        { key: 'order_tag', value: 'cart', description: '', enabled: true, type: 'text' },
        { key: 'sample_goods[0][sku_id]', value: '100452', description: '', enabled: true, type: 'text' },
        { key: 'token', value: 'demo+token==', description: '', enabled: true, type: 'text' },
        { key: '', value: '', description: '', enabled: true, type: 'text' },
      ]);
    }
  );

  it('从弹窗导入 cURL 并回填请求表单', () => {
    useRequestStore.setState({
      currentHistoryId: 5,
      currentProjectId: 1,
      currentModuleId: 2,
      currentEndpointId: 3,
      suppressPersistToProject: true,
      projectGlobalConfig: {
        headers: [{ key: 'Authorization', value: 'Bearer old-project', description: '' }],
        variables: [],
      },
    });
    render(
      <RequestBuilder
        onSendHttp={noop}
        onConnectWs={noop}
        onDisconnectWs={noop}
        onConnectSse={noop}
        onDisconnectSse={noop}
        wsConnected={false}
        sseConnected={false}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '导入 cURL 命令' }));
    const curlInput = screen.getByPlaceholderText('curl -X POST ...');
    expect(curlInput.tagName).toBe('TEXTAREA');
    fireEvent.change(curlInput, {
      target: {
        value:
          "curl -X POST -H 'Content-Type: application/json' -d '{\"name\":\"Ada\"}' 'https://api.example.com/users?source=cli'",
      },
    });
    fireEvent.click(screen.getByRole('button', { name: '填充请求' }));

    const state = useRequestStore.getState();
    expect(state.currentHistoryId).toBeNull();
    expect(state.currentProjectId).toBeNull();
    expect(state.getResolvedForSend().headers).not.toHaveProperty('Authorization');
    expect(state.protocol).toBe('http');
    expect(state.method).toBe('POST');
    expect(state.url).toBe('https://api.example.com/users');
    expect(state.headers[0]).toMatchObject({
      key: 'Content-Type',
      value: 'application/json',
    });
    expect(state.queryParams[0]).toMatchObject({ key: 'source', value: 'cli' });
    expect(state.bodyType).toBe('raw');
    expect(state.rawType).toBe('json');
    expect(state.body).toBe('{"name":"Ada"}');
  });

  it('导入无效 cURL 时保留当前请求', () => {
    useRequestStore.getState().setMethod('PATCH');
    render(
      <RequestBuilder
        onSendHttp={noop}
        onConnectWs={noop}
        onDisconnectWs={noop}
        onConnectSse={noop}
        onDisconnectSse={noop}
        wsConnected={false}
        sseConnected={false}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '导入 cURL 命令' }));
    fireEvent.change(screen.getByPlaceholderText('curl -X POST ...'), {
      target: { value: 'curl -X POST -d {}' },
    });
    fireEvent.click(screen.getByRole('button', { name: '填充请求' }));

    expect(useRequestStore.getState().method).toBe('PATCH');
    expect(useRequestStore.getState().url).toBe('https://example.com/api');
  });
});

it('HTTP 加载时允许在地址清空后点击取消', async () => {
  const { useResponseStore } = await import('../../stores/responseStore');
  await useRequestStore.getState().newRequest();
  useResponseStore.getState().setHttpResponse({ loading: true });
  const cancel = vi.fn();
  const send = vi.fn();
  render(<RequestBuilder onSendHttp={send} onCancelHttp={cancel} onConnectWs={noop}
    onDisconnectWs={noop} onConnectSse={noop} onDisconnectSse={noop} wsConnected={false} sseConnected={false} />);
  fireEvent.click(screen.getByRole('button', { name: '取消' }));
  expect(cancel).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
});

it('发送快捷键避开输入法、已消费事件、失活工作台和内外层弹窗', () => {
  useRequestStore.setState({ protocol: 'http', url: 'https://example.test' });
  const send = vi.fn();
  const props = {
    onSendHttp: send, onConnectWs: noop, onDisconnectWs: noop,
    onConnectSse: noop, onDisconnectSse: noop, wsConnected: false, sseConnected: false,
  };
  const { rerender } = render(<RequestBuilder {...props} workspaceActive={false} />);
  const shortcut = { key: 'Enter', ctrlKey: true };
  fireEvent.keyDown(document, shortcut);
  rerender(<RequestBuilder {...props} />);
  fireEvent.keyDown(document, { ...shortcut, isComposing: true });
  fireEvent.keyDown(document, { ...shortcut, keyCode: 229 });
  const consumed = new KeyboardEvent('keydown', { ...shortcut, cancelable: true });
  consumed.preventDefault();
  fireEvent(document, consumed);
  fireEvent.click(screen.getByRole('button', { name: '导入 cURL 命令' }));
  fireEvent.keyDown(document, shortcut);
  const backup = document.createElement('dialog');
  backup.id = 'backupDialog';
  backup.open = true;
  document.body.appendChild(backup);
  try {
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByRole('dialog', { name: '导入 cURL 命令' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    fireEvent.keyDown(document, { key: 'Enter', metaKey: true });
    expect(send).not.toHaveBeenCalled();
    backup.open = false;
    fireEvent.keyDown(document, shortcut);
    expect(send).toHaveBeenCalledOnce();
  } finally {
    backup.remove();
  }
});
