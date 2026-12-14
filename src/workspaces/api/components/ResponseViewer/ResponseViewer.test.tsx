import { describe, it, expect, beforeEach, vi, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import {
  ResponseViewer,
  getContentTypeFromHeaders,
  isHtmlResponse,
  getTextToCopyFromResponseBody,
} from './ResponseViewer';
import { useResponseStore } from '../../stores/responseStore';
import { useErrorLogStore } from '../../stores/errorLogStore';
import { useSettingsStore } from '../../stores/settingsStore';

describe('getContentTypeFromHeaders', () => {
  it('返回 content-type 的值，不区分头名大小写', () => {
    expect(getContentTypeFromHeaders({ 'content-type': 'text/html' })).toBe('text/html');
    expect(getContentTypeFromHeaders({ 'Content-Type': 'application/json' })).toBe(
      'application/json'
    );
    expect(getContentTypeFromHeaders({ 'CONTENT-TYPE': 'text/plain' })).toBe('text/plain');
  });

  it('支持带参数的 content-type', () => {
    expect(
      getContentTypeFromHeaders({ 'content-type': 'text/html; charset=utf-8' })
    ).toBe('text/html; charset=utf-8');
  });

  it('无 content-type 时返回 undefined', () => {
    expect(getContentTypeFromHeaders({})).toBeUndefined();
    expect(getContentTypeFromHeaders({ 'X-Custom': 'foo' })).toBeUndefined();
  });
});

describe('getTextToCopyFromResponseBody', () => {
  it('空字符串返回空', () => {
    expect(getTextToCopyFromResponseBody('')).toBe('');
  });

  it('合法 JSON 返回格式化文本', () => {
    expect(getTextToCopyFromResponseBody('{"a":1}')).toBe('{\n  "a": 1\n}');
  });

  it('非 JSON 返回原文', () => {
    expect(getTextToCopyFromResponseBody('plain text')).toBe('plain text');
  });
});

describe('isHtmlResponse', () => {
  it('content-type 为 text/html 时返回 true', () => {
    expect(isHtmlResponse({ 'content-type': 'text/html' })).toBe(true);
    expect(isHtmlResponse({ 'Content-Type': 'text/html; charset=utf-8' })).toBe(true);
  });

  it('content-type 非 text/html 时返回 false', () => {
    expect(isHtmlResponse({ 'content-type': 'application/json' })).toBe(false);
    expect(isHtmlResponse({ 'content-type': 'text/plain' })).toBe(false);
    expect(isHtmlResponse({})).toBe(false);
  });
});

describe('ResponseViewer text/html 美化显示', () => {
  beforeEach(() => {
    useResponseStore.getState().setHttpResponse({
      loading: false,
      error: undefined,
      headers: {},
      body: '',
    });
    useErrorLogStore.setState({ entries: [] });
    useSettingsStore.setState({ collectErrorLogs: false });
  });

  it('当 content-type 为 text/html 且有 body 时显示预览与源代码切换', () => {
    useResponseStore.getState().setHttpResponse({
      status: 200,
      statusText: 'OK',
      headers: { 'content-type': 'text/html; charset=utf-8' },
      body: '<html><body><h1>Hello</h1></body></html>',
      loading: false,
    });

    render(<ResponseViewer />);

    expect(screen.getByRole('button', { name: '预览' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '源代码' })).toBeInTheDocument();
  });

  it('当 content-type 为 text/html 时默认显示 iframe 预览', () => {
    const htmlBody = '<html><body><p>Preview content</p></body></html>';
    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: { 'Content-Type': 'text/html' },
      body: htmlBody,
      loading: false,
    });

    render(<ResponseViewer />);

    const iframe = screen.getByTitle('HTML 预览');
    expect(iframe).toBeInTheDocument();
    expect(iframe.getAttribute('srcdoc')?.endsWith(htmlBody)).toBe(true);
    expect(iframe).toHaveAttribute('sandbox', '');
    expect(iframe.getAttribute('sandbox')).not.toMatch(/allow-same-origin|allow-scripts/);
  });

  it('静态预览在响应内容之前限定可加载资源，源代码保持原样', () => {
    const body = '<style>p{color:red}</style><p>静态内容</p><img src="asset://localhost/test.png">';
    useResponseStore.getState().setHttpResponse({ status: 200, headers: { 'Content-Type': 'text/html' }, body });
    render(<ResponseViewer />);
    const src = screen.getByTitle('HTML 预览').getAttribute('srcdoc')!;
    const doc = new DOMParser().parseFromString(src, 'text/html');
    const policy = doc.head.firstElementChild;
    expect(policy?.getAttribute('http-equiv')).toBe('Content-Security-Policy');
    expect(policy?.getAttribute('content')).toContain("default-src 'none'");
    expect(policy?.getAttribute('content')).toMatch(/img-src data:;/);
    expect(doc.body.querySelector('p')?.textContent).toBe('静态内容');
    expect(doc.querySelector('style')?.textContent).toBe('p{color:red}');
    fireEvent.click(screen.getByRole('button', { name: '源代码' }));
    expect(screen.getByText(body)).toBeInTheDocument();
  });

  it('非 text/html 响应不显示 HTML 预览选项卡', () => {
    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: { 'content-type': 'application/json' },
      body: '{"a":1}',
      loading: false,
    });

    render(<ResponseViewer />);

    expect(screen.queryByRole('button', { name: '预览' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '源代码' })).not.toBeInTheDocument();
    expect(screen.queryByTitle('HTML 预览')).not.toBeInTheDocument();
  });

  it('当 JSON 含 code/message/data/title 且 data 为空字符串时仍显示内容', () => {
    const body =
      '{"code":"-50","message":"\\u65e0\\u6cd5\\u83b7\\u53d6\\u4f1a\\u5458\\u767b\\u5f55\\u4fe1\\u606f","data":"","title":"\\u83b7\\u53d6\\u4f1a\\u5458\\u8be6\\u7ec6\\u4fe1\\u606f"}';
    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: { 'content-type': 'application/json' },
      body,
      loading: false,
    });

    render(<ResponseViewer />);

    // 应显示 JSON 内容，而非空响应体
    expect(screen.queryByText('空响应体')).not.toBeInTheDocument();
    expect(screen.getByText(/无法获取会员登录信息/)).toBeInTheDocument();
  });

  it('当 Content-Type 为 text/html 但 body 为 JSON 时按 JSON 显示', () => {
    const body =
      '{"code":"-50","message":"\\u65e0\\u6cd5\\u83b7\\u53d6\\u4f1a\\u5458\\u767b\\u5f55\\u4fe1\\u606f","data":"","title":"\\u83b7\\u53d6\\u4f1a\\u5458\\u8be6\\u7ec6\\u4fe1\\u606f"}';
    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: { 'content-type': 'text/html; charset=utf-8' },
      body,
      loading: false,
    });

    render(<ResponseViewer />);

    // 应显示 JSON 树视图，而非 HTML 预览（避免 iframe 中 JSON 显示异常）
    expect(screen.queryByTitle('HTML 预览')).not.toBeInTheDocument();
    expect(screen.getByText(/无法获取会员登录信息/)).toBeInTheDocument();
  });

  it('错误日志标签可展示收集到的详细错误', () => {
    useSettingsStore.getState().setCollectErrorLogs(true);
    useErrorLogStore.getState().addEntry({
      source: 'http',
      message: 'request failed',
      detail: 'timeout',
      context: { method: 'GET', url: 'https://example.com' },
    });
    useResponseStore.getState().setHttpResponse({
      status: 500,
      headers: {},
      body: '',
      loading: false,
    });

    render(<ResponseViewer />);

    fireEvent.click(screen.getByRole('button', { name: /错误日志/ }));
    expect(screen.getByText('request failed')).toBeInTheDocument();
    expect(screen.getByText(/timeout/)).toBeInTheDocument();
    expect(screen.getByText(/https:\/\/example.com/)).toBeInTheDocument();
  });
});

describe('ResponseViewer 复制响应体', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('Body 标签下无 body 时复制按钮禁用', () => {
    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: {},
      body: '',
      loading: false,
    });
    render(<ResponseViewer />);
    expect(screen.getByRole('button', { name: '复制响应体' })).toBeDisabled();
  });

  it('Headers 标签下无响应头时复制按钮禁用且文案为复制全部响应头', () => {
    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: {},
      body: '{"x":1}',
      loading: false,
    });
    render(<ResponseViewer />);
    fireEvent.click(screen.getByRole('button', { name: 'Headers' }));
    expect(screen.getByRole('button', { name: '复制全部响应头' })).toBeDisabled();
  });

  it('点击复制将格式化后的 JSON 写入剪贴板', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });

    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: { 'content-type': 'application/json' },
      body: '{"x":1}',
      loading: false,
    });
    render(<ResponseViewer />);
    fireEvent.click(screen.getByRole('button', { name: '复制响应体' }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith('{\n  "x": 1\n}');
    });
  });

  it('Headers 标签下点击复制写入全部响应头', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });

    useResponseStore.getState().setHttpResponse({
      status: 200,
      headers: { 'X-Test': 'a', 'Content-Type': 'application/json' },
      body: '{}',
      loading: false,
    });
    render(<ResponseViewer />);
    fireEvent.click(screen.getByRole('button', { name: 'Headers' }));
    fireEvent.click(screen.getByRole('button', { name: '复制全部响应头' }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith('X-Test: a\nContent-Type: application/json');
    });
  });

  it('复制错误日志只能得到脱敏副本', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    useSettingsStore.getState().setCollectErrorLogs(true);
    useErrorLogStore.getState().clearEntries();
    useErrorLogStore.getState().addEntry({
      source: 'http',
      message: 'request failed',
      context: {
        method: 'GET',
        resolvedUrl: 'https://example.com/api?token=copy-query-secret',
        headers: { Authorization: 'Bearer copy-auth-secret', Cookie: 'session=copy-cookie-secret' },
      },
    });
    render(<ResponseViewer />);
    fireEvent.click(screen.getByRole('button', { name: /错误日志/ }));
    fireEvent.click(screen.getByRole('button', { name: '复制错误日志' }));
    await waitFor(() => expect(writeText).toHaveBeenCalled());
    const copied = writeText.mock.calls[0][0] as string;
    expect(copied).toContain('request failed');
    expect(copied).toContain('[REDACTED]');
    expect(copied).not.toContain('copy-query-secret');
    expect(copied).not.toContain('copy-auth-secret');
    expect(copied).not.toContain('copy-cookie-secret');
  });
});

it('切换标签及搜索时只解析一次 JSON，显示截断和多值响应头', () => {
  const body = '{"memoized":"once"}';
  useResponseStore.getState().setHttpResponse({
    body, truncated: true, headers: { 'set-cookie': 'a=1\nb=2' }, loading: false,
  });
  const parse = vi.spyOn(JSON, 'parse');
  try {
    render(<ResponseViewer />);
    expect(screen.getByText(/响应已截断/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Headers' }));
    expect(document.querySelector('.response-header-value')?.textContent).toBe('a=1\nb=2');
    fireEvent.click(screen.getByRole('button', { name: 'Body' }));
    fireEvent.keyDown(document, { key: 'f', ctrlKey: true });
    fireEvent.change(screen.getByPlaceholderText('搜索...'), { target: { value: 'once' } });
    expect(parse.mock.calls.filter(([value]) => value === body)).toHaveLength(1);
  } finally {
    parse.mockRestore();
  }
});

it('响应搜索快捷键忽略输入法、已消费事件和顶层弹窗', () => {
  useResponseStore.getState().setHttpResponse({ body: 'test', loading: false, headers: {} });
  render(<ResponseViewer />);
  const shortcut = { key: 'f', metaKey: true };
  const check = (options = {}) => {
    fireEvent.keyDown(document, { ...shortcut, ...options });
    expect(screen.queryByPlaceholderText('搜索...')).toBeNull();
  };
  check({ isComposing: true });
  check({ keyCode: 229 });
  const consumed = new KeyboardEvent('keydown', { ...shortcut, cancelable: true });
  consumed.preventDefault();
  fireEvent(document, consumed);
  expect(screen.queryByPlaceholderText('搜索...')).toBeNull();
  const overlay = document.createElement('div');
  overlay.id = 'globalBackupModal';
  document.body.appendChild(overlay);
  try {
    check();
    overlay.hidden = true;
    fireEvent.keyDown(document, shortcut);
    expect(screen.getByPlaceholderText('搜索...')).toBeInTheDocument();
    overlay.hidden = false;
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByPlaceholderText('搜索...')).toBeInTheDocument();
  } finally {
    overlay.remove();
  }
});

const files = vi.hoisted(() => ({ save: vi.fn(), writeFile: vi.fn(), writeTextFile: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: files.save }));
vi.mock('@tauri-apps/plugin-fs', () => ({ writeFile: files.writeFile, writeTextFile: files.writeTextFile }));

describe('保存响应', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useResponseStore.getState().reset();
  });

  it('按实际字节显示大小，优先使用安全的 UTF-8 附件名并无损保存二进制', async () => {
    useResponseStore.getState().setHttpResponse({
      status: 200, body: '�\0�', sizeBytes: 3, bodyBase64: '/wCA',
      headers: {
        'Content-Type': 'application/octet-stream',
        'CONTENT-DISPOSITION': "attachment; filename=fallback.png; filename*=UTF-8''..%2F%E5%9B%BE.png",
      },
    });
    files.save.mockResolvedValueOnce('/tmp/image.png');
    render(<ResponseViewer />);
    expect(screen.getByText('3 B')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '保存响应' }));
    await waitFor(() => expect(files.writeFile).toHaveBeenCalledWith('/tmp/image.png', new Uint8Array([255, 0, 128])));
    expect(files.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: '图.png' }));
    expect(files.writeTextFile).not.toHaveBeenCalled();
  });

  it('恢复历史后按 UTF-8 计数，保存未格式化的原文且不复用上次的字节', async () => {
    const { setHttpResponse } = useResponseStore.getState();
    setHttpResponse({ status: 200, body: '�', bodyBase64: '/w==', sizeBytes: 1, truncated: true });
    setHttpResponse({ status: 200, body: '{"a":"中"}', headers: { 'content-type': 'application/json; charset=utf-8' } });
    files.save.mockResolvedValueOnce('/tmp/body.json');
    render(<ResponseViewer />);
    expect(screen.getByText('11 B')).toBeInTheDocument();
    expect(screen.queryByText(/响应已截断/)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '保存响应' }));
    await waitFor(() => expect(files.writeTextFile).toHaveBeenCalledWith('/tmp/body.json', '{"a":"中"}'));
    expect(files.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: 'response.json' }));
  });

  it.each([[1434, '1.4 KB'], [2411725, '2.3 MB']] as const)('展示截断后保留的 %i 字节，取消时不写文件', async (sizeBytes, label) => {
    useResponseStore.getState().setHttpResponse({ status: 200, body: 'abc', sizeBytes, truncated: true, headers: { 'content-type': 'application/pdf' } });
    files.save.mockResolvedValueOnce(null);
    render(<ResponseViewer />);
    expect(screen.getByText(label)).toBeInTheDocument();
    expect(screen.getByText(/响应已截断/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '保存响应' }));
    await waitFor(() => expect(files.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: 'response.pdf' })));
    expect(files.writeFile).not.toHaveBeenCalled();
    expect(files.writeTextFile).not.toHaveBeenCalled();
  });
});

it('JSON 树、搜索与格式化复制保留正负大整数和数字字符串的类型', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
  const body = '{"id":9007199254740993,"ids":[12345678901234567890,-18446744073709551615],"str":"9007199254740993","price":0.123456789012345}';
  try {
    useResponseStore.getState().setHttpResponse({ status: 200, body, headers: {} });
    render(<ResponseViewer />);
    for (const value of ['9007199254740993', '12345678901234567890', '-18446744073709551615']) {
      expect(screen.getByText(value)).toHaveClass('apix-json-number');
    }
    fireEvent.keyDown(document, { key: 'f', ctrlKey: true });
    fireEvent.change(screen.getByPlaceholderText('搜索...'), { target: { value: '12345678901234567890' } });
    expect(document.querySelector('mark')?.textContent).toBe('12345678901234567890');
    fireEvent.click(screen.getByRole('button', { name: '复制响应体' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledOnce());
    const copied = writeText.mock.calls[0][0];
    expect(copied).toContain('\n  "id": 9007199254740993,');
    expect(copied.replace(/\s/g, '')).toBe(body);
    expect(JSON.parse(copied).str).toBe('9007199254740993');
  } finally {
    vi.unstubAllGlobals();
  }
});
