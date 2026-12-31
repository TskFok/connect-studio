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

    const btn = screen.getByRole('button', { name: '复制为 cURL 命令' });
    expect(btn).toBeInTheDocument();
    expect(btn.querySelector('svg')).toBeInTheDocument();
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

    fireEvent.mouseDown(screen.getByRole('tab', { name: 'Body' }));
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

    fireEvent.mouseDown(screen.getByRole('tab', { name: 'Body' }));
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

      fireEvent.mouseDown(screen.getByRole('tab', { name: 'Body' }));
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

it('参数表格：改描述保留地址末尾的 &，改启用状态或键值则清除；空值等号标记只随键值清除', () => {
  const row = { key: 'a', value: '', description: '', enabled: true, queryEmptyShowsEquals: true };
  useRequestStore.setState({ protocol: 'http', queryParams: [row], queryTrailingAmpersand: true });
  render(<RequestBuilder onSendHttp={noop} onConnectWs={noop} onDisconnectWs={noop}
    onConnectSse={noop} onDisconnectSse={noop} wsConnected={false} sseConnected={false} />);
  const state = useRequestStore.getState;

  fireEvent.change(screen.getByPlaceholderText('描述（不参与请求）'), { target: { value: '说明' } });
  expect(state()).toMatchObject({ queryTrailingAmpersand: true, queryParams: [{ ...row, description: '说明' }] });

  fireEvent.click(screen.getByRole('checkbox', { name: '启用第 1 行' }));
  expect(state()).toMatchObject({
    queryTrailingAmpersand: false,
    queryParams: [{ enabled: false, queryEmptyShowsEquals: true }],
  });

  fireEvent.change(screen.getByPlaceholderText('value'), { target: { value: '1' } });
  expect(state().queryParams[0]).toMatchObject({ value: '1' });
  expect(state().queryParams[0].queryEmptyShowsEquals).toBeUndefined();
});

it('WebSocket 消息按 Enter 发送并清空，组字时不发送，未发送的内容切换标签后保留', () => {
  useRequestStore.setState({ protocol: 'ws', url: 'ws://localhost' });
  const send = vi.fn();
  render(<RequestBuilder onSendHttp={noop} onConnectWs={noop} onDisconnectWs={noop} onConnectSse={noop}
    onDisconnectSse={noop} onSendWsMessage={send} wsConnected sseConnected={false} />);
  const open = (name: string) => fireEvent.mouseDown(screen.getByRole('tab', { name }));
  open('Messages');
  fireEvent.change(screen.getByPlaceholderText('输入消息并发送'), { target: { value: '你好' } });
  open('Headers');
  open('Messages');
  const input = screen.getByPlaceholderText('输入消息并发送');
  expect(input).toHaveValue('你好');
  fireEvent.keyDown(input, { key: 'Enter', keyCode: 229 });
  expect(send).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: 'Enter' });
  expect(send).toHaveBeenCalledExactlyOnceWith('你好');
  expect(input).toHaveValue('');
});
