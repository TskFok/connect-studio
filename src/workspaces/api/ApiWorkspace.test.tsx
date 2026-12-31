import { readFileSync } from 'node:fs';
import { message } from '@tauri-apps/plugin-dialog';
import * as db from './lib/db';
import { sendHttpRequest, cancelHttpRequest, type HttpResponse } from './lib/http';
import { useResponseStore } from './stores/responseStore';
import { useErrorLogStore } from './stores/errorLogStore';
import { StreamSession } from './hooks/streamSession';
import { act, fireEvent, screen, within, waitFor } from '@testing-library/react';
import { render } from '../../test/renderWithQueries';
import { createRef, type ReactNode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { queryClient } from '../../lib/queryClient';
import { WorkspaceVisibleContext } from '@/components/ui/workspace-visible';
import { ApiWorkspace, type ApiWorkspaceHandle } from './ApiWorkspace';
import { useRequestStore } from './stores/requestStore';
import { useSettingsStore } from './stores/settingsStore';

vi.mock('@tauri-apps/plugin-dialog', () => ({
  message: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('./lib/db', () => ({
  initDb: vi.fn().mockResolvedValue(undefined),
  getProject: vi.fn().mockResolvedValue(null),
  updateProject: vi.fn(), updateApiEndpoint: vi.fn(), addApiEndpoint: vi.fn(),
  getHistory: vi.fn().mockResolvedValue([{ id: 42, protocol: 'http', method: 'GET', url: 'https://history.test' }]),
  addHistory: vi.fn(), updateHistory: vi.fn(), updateApiEndpointResponse: vi.fn(),
  getFavoriteById: vi.fn(), updateFavorite: vi.fn(),
}));

const response = { status: 200, statusText: 'OK', headers: {}, body: 'old', timeMs: 1 };
vi.mock('./lib/http', async importOriginal => ({
  ...await importOriginal<typeof import('./lib/http')>(),
  sendHttpRequest: vi.fn(), cancelHttpRequest: vi.fn(),
}));

vi.mock('./components/RequestBuilder', () => ({
  RequestBuilder: ({ workspaceActive, onSendHttp }: { workspaceActive?: boolean; onSendHttp: () => void }) => (
    <div onClick={onSendHttp} data-testid="request-builder" data-active={String(workspaceActive)}>
      RequestBuilder
    </div>
  ),
}));

vi.mock('./components/ResponseViewer', () => ({
  ResponseViewer: ({ workspaceActive }: { workspaceActive?: boolean }) => (
    <div data-testid="response-viewer" data-active={String(workspaceActive)}>
      ResponseViewer
    </div>
  ),
}));

vi.mock('./components/StreamViewer', () => ({
  StreamViewer: () => <div>StreamViewer</div>,
}));

vi.mock('./components/FavoritesPanel', () => ({
  FavoritesPanel: () => <div>FavoritesPanel</div>,
}));

vi.mock('./components/ProjectTreePanel', () => ({
  ProjectTreePanel: () => <div>ProjectTreePanel</div>,
}));

vi.mock('./components/ProjectGlobalsPanel', () => ({
  ProjectGlobalsPanel: () => <div>ProjectGlobalsPanel</div>,
}));

vi.mock('./components/FastTooltip/FastTooltip', () => ({
  FastTooltip: ({ children }: { children: ReactNode }) => <>{children}</>,
}));

describe('ApiWorkspace', () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    Object.defineProperty(window, 'localStorage', {
      value: {
        getItem: vi.fn().mockReturnValue(null),
        setItem: vi.fn(),
        removeItem: vi.fn(),
      },
      configurable: true,
    });
    window.matchMedia = vi.fn().mockReturnValue({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    });
    useRequestStore.setState(useRequestStore.getInitialState(), true);
    useResponseStore.getState().reset('http');
    useSettingsStore.getState().setCollectErrorLogs(false);
    useSettingsStore.getState().setIgnoreTlsCertificateErrors(false);
  });

  it('项目未选模块时提示选择并保留草稿，选中后新建归属该模块的请求', async () => {
    useRequestStore.setState({ url: '/unsent' });
    render(<ApiWorkspace />);
    const create = screen.getByRole('button', { name: '+ 新建' });
    await act(async () => { fireEvent.click(create); });
    expect(message).toHaveBeenCalledWith(expect.stringContaining('模块名称'), { title: 'Connect Studio', kind: 'info' });
    expect(useRequestStore.getState().url).toBe('/unsent');
    act(() => useRequestStore.getState().setNewEndpointTargetModule({ projectId: 1, moduleId: 2 }));
    await act(async () => { fireEvent.click(create); });
    expect(message).toHaveBeenCalledOnce();
    expect(useRequestStore.getState()).toMatchObject({
      currentProjectId: 1, currentModuleId: 2, currentEndpointId: null, url: '',
    });
  });

  it('历史页只读取当前协议，允许直接新建独立请求', async () => {
    useRequestStore.setState({ url: '/unsent', protocol: 'ws' });
    render(<ApiWorkspace />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '历史' })); });
    expect(db.getHistory).toHaveBeenCalledWith('ws');
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '+ 新建' })); });
    expect(message).not.toHaveBeenCalled();
    expect(useRequestStore.getState()).toMatchObject({ currentProjectId: null, currentModuleId: null, url: '' });
    expect(db.getHistory).toHaveBeenLastCalledWith('http');
  });

  it('单层根节点下真实折叠规则隐藏侧栏与分隔条', () => {
    const css = readFileSync('src/workspaces/api/styles/api-workspace.css', 'utf8');
    expect(css).not.toMatch(/\.api-workspace-root\)?\s+\.api-workspace-root\b/);
    const style = document.createElement('style');
    style.textContent = css;
    document.head.appendChild(style);
    try {
      const ref = createRef<ApiWorkspaceHandle>();
      const { container } = render(<ApiWorkspace ref={ref} />);
      act(() => ref.current!.toggleSidebar());
      const rules = Array.from(style.sheet!.cssRules).filter((rule): rule is CSSStyleRule =>
        rule instanceof CSSStyleRule && rule.selectorText.includes('.api-sidebar-collapsed'));
      for (const element of ['.sidebar', '.sidebar-resizer']) {
        const node = container.querySelector('.api-workspace-root ' + element + '.api-sidebar-collapsed')!;
        expect(rules.some(rule => node.matches(rule.selectorText) && rule.style.display === 'none')).toBe(true);
        expect(getComputedStyle(node).display).toBe('none');
      }
    } finally {
      style.remove();
    }
  });

  it('从画布头部切换协议，侧栏与分屏均保留各自的位置', () => {
    const { container } = render(<ApiWorkspace />);
    const root = container.querySelector('.api-workspace-root');
    const sheet = root?.querySelector(':scope > .cs-sheet');
    const header = sheet?.querySelector(':scope > header');

    expect(root?.querySelector(':scope > .sidebar .cs-segmented')).toBeInTheDocument();
    expect(root?.querySelector(':scope > .sidebar-resizer')).toBeInTheDocument();
    expect(sheet).toContainElement(screen.getByTestId('request-builder'));
    expect(sheet).toContainElement(screen.getByTestId('response-viewer'));

    const ws = screen.getByRole('button', { name: 'WebSocket' });
    expect(header).toContainElement(ws);
    fireEvent.click(ws);
    expect(useRequestStore.getState().protocol).toBe('ws');
    expect(ws).toHaveAttribute('aria-pressed', 'true');
    expect(header).toContainElement(screen.getByText('空闲超时'));
  });

  it.each(['ws', 'sse'] as const)('覆盖恢复释放 %s 且不向新库写回，清空表单、响应、弹窗和旧来源', async protocol => {
    useRequestStore.setState({
      protocol, url: 'https://old.test', headers: [{ key: 'token', value: 'secret', description: '' }],
      body: '旧正文', queryParams: [{ key: 'q', value: 'old', description: '' }], endpointRemark: '旧备注',
      currentProjectId: 1, currentModuleId: 2, currentEndpointId: 3, currentFavoriteId: 4,
      newEndpointTargetModule: { projectId: 1, moduleId: 2 }, projectGlobalConfig: { headers: [], variables: [] },
    });
    const session = new StreamSession(protocol, 'https://old.test');
    const cleanup = vi.fn().mockResolvedValue(undefined);
    session.cleanup = cleanup;
    session.connected();
    useResponseStore.getState().setHttpResponse({ body: '旧响应', headers: { cookie: 'secret' }, status: 200 });
    useResponseStore.getState().addStreamMessage({ direction: 'in', timestamp: 1, content: '旧消息' });
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');
    const ref = createRef<ApiWorkspaceHandle>();
    render(<ApiWorkspace ref={ref} />);
    act(() => { ref.current!.openEnvironmentQuickEdit(); });
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    await act(() => ref.current!.reload('replace'));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(session.signal.aborted).toBe(true);
    expect(cleanup).toHaveBeenCalledOnce();
    expect(db.updateProject).not.toHaveBeenCalled();
    expect(db.getFavoriteById).not.toHaveBeenCalled();
    expect(db.updateFavorite).not.toHaveBeenCalled();
    expect(db.addHistory).not.toHaveBeenCalled();
    expect(useRequestStore.getState()).toEqual(useRequestStore.getInitialState());
    expect(useResponseStore.getState()).toMatchObject({
      mode: 'http', http: { body: '', headers: {}, loading: false },
      stream: { messages: [], connected: false, loading: false },
    });
    expect(invalidate.mock.calls.map(([filters]) => filters?.queryKey)).toEqual([
      ['api', 'project-tree'], ['api', 'favorites'], ['api', 'history'],
    ]);
    expect(useResponseStore.getState().http).toEqual(useResponseStore.getInitialState().http);
  });

  it('覆盖恢复取消飞行中的 HTTP 请求，迟到的响应不能写入恢复后的历史', async () => {
    useRequestStore.setState({ url: 'https://old.test', currentHistoryId: 5, suppressPersistToProject: true });
    let finish!: (res: HttpResponse) => void;
    vi.mocked(sendHttpRequest).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    const ref = createRef<ApiWorkspaceHandle>();
    render(<ApiWorkspace ref={ref} />);
    fireEvent.click(screen.getByTestId('request-builder'));
    await waitFor(() => expect(sendHttpRequest).toHaveBeenCalledOnce());
    const options = vi.mocked(sendHttpRequest).mock.calls[0][0];
    await act(() => ref.current!.reload('replace'));
    expect(cancelHttpRequest).toHaveBeenCalledWith(options.requestId);
    expect(options.signal!.aborted).toBe(true);
    await act(async () => { finish(response); });
    expect(useRequestStore.getState().currentHistoryId).toBeNull();
    expect(useResponseStore.getState().http.body).toBe('');
    expect(db.updateHistory).not.toHaveBeenCalled();
  });

  it('等待响应和新增历史写完后，备份已绑定接口未发送的最新草稿', async () => {
    useRequestStore.setState({
      currentProjectId: 1, currentModuleId: 2, currentEndpointId: 3, url: '/sent',
      projectGlobalConfig: { headers: [], variables: [], baseUrl: 'https://api.test' },
    });
    let finishResponse!: () => void, finishHistory!: () => void;
    vi.mocked(db.updateApiEndpointResponse).mockReturnValueOnce(new Promise(resolve => { finishResponse = resolve; }));
    vi.mocked(db.addHistory).mockReturnValueOnce(new Promise(resolve => { finishHistory = resolve; }));
    vi.mocked(sendHttpRequest).mockResolvedValueOnce(response);
    const ref = createRef<ApiWorkspaceHandle>();
    render(<ApiWorkspace ref={ref} />);
    fireEvent.click(screen.getByTestId('request-builder'));
    await waitFor(() => expect(db.updateApiEndpointResponse).toHaveBeenCalledOnce());
    const request = useRequestStore.getState();
    request.setUrl('/draft');
    request.setEndpointRemark('新名称');
    request.setBody('未发送');
    const ready = vi.fn();
    const backup = ref.current!.flushBackupState().then(resume => { ready(); resume(); });
    await act(async () => { finishResponse(); });
    expect(db.addHistory).toHaveBeenCalledOnce();
    expect(ready).not.toHaveBeenCalled();
    expect(db.updateApiEndpoint).toHaveBeenCalledOnce();
    await act(async () => { finishHistory(); await backup; });
    expect(ready).toHaveBeenCalledOnce();
    expect(db.updateApiEndpoint).toHaveBeenLastCalledWith(3, expect.objectContaining({
      url: '/draft', name: '新名称', body: request.getBodyForStorage(),
      headers: request.getHeadersForStorage(), params: request.getParamsForStorage(),
    }));
    expect(db.addApiEndpoint).not.toHaveBeenCalled();
  });

  it.each([
    {}, { currentProjectId: 1, currentModuleId: 2 },
    { currentProjectId: 1, currentModuleId: 2, currentEndpointId: 3, suppressPersistToProject: true },
    { currentHistoryId: 4 }, { currentFavoriteId: 5 },
  ])('备份跳过未绑定或独立的请求 %j', async source => {
    useRequestStore.setState({ url: '/temp', ...source });
    const ref = createRef<ApiWorkspaceHandle>();
    render(<ApiWorkspace ref={ref} />);
    const resume = await ref.current!.flushBackupState();
    resume();
    expect(db.updateApiEndpoint).not.toHaveBeenCalled();
    expect(db.addApiEndpoint).not.toHaveBeenCalled();
  });

  it.each(['merge', 'replace'] as const)('备份期间返回的响应在 %s 后按库归属恢复或丢弃', async mode => {
    useRequestStore.setState({ url: 'https://old.test' });
    const ref = createRef<ApiWorkspaceHandle>();
    let finish!: (res: HttpResponse) => void;
    vi.mocked(sendHttpRequest).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    render(<ApiWorkspace ref={ref} />);
    fireEvent.click(screen.getByTestId('request-builder'));
    await waitFor(() => expect(sendHttpRequest).toHaveBeenCalledOnce());
    const resume = await ref.current!.flushBackupState();
    try {
      await act(async () => { finish(response); });
      expect(db.addHistory).not.toHaveBeenCalled();
      await act(() => ref.current!.reload(mode));
    } finally {
      await act(async () => { resume(); });
    }
    expect(db.addHistory).toHaveBeenCalledTimes(mode === 'merge' ? 1 : 0);
  });

  it('已绑定接口写入失败会阻止备份并释放写队列', async () => {
    useRequestStore.setState({ currentProjectId: 1, currentModuleId: 2, currentEndpointId: 3, url: '/draft' });
    vi.mocked(db.updateApiEndpoint).mockRejectedValueOnce(new Error('写入失败'));
    const ref = createRef<ApiWorkspaceHandle>();
    render(<ApiWorkspace ref={ref} />);
    await expect(ref.current!.flushBackupState()).rejects.toThrow('写入失败');
    const resume = await ref.current!.flushBackupState();
    resume();
    expect(db.updateApiEndpoint).toHaveBeenCalledTimes(2);
  });

  it('宿主 closeModals 可关闭失活工作台内的历史收藏弹窗', async () => {
    const ref = createRef<ApiWorkspaceHandle>();
    const workspace = (active: boolean) => (
      <WorkspaceVisibleContext.Provider value={active}>
        <ApiWorkspace ref={ref} active={active} />
      </WorkspaceVisibleContext.Provider>
    );
    const { rerender } = render(workspace(true));
    fireEvent.click(screen.getByRole('button', { name: '历史' }));
    fireEvent.click(await screen.findByRole('button', { name: '收藏此记录' }));
    rerender(workspace(false));
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByRole('dialog', { name: '收藏请求' })).toBeInTheDocument();
    act(() => ref.current!.closeModals());
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('工作台激活时收集并脱敏全局异常，失活或卸载后停止收集', () => {
    useSettingsStore.getState().setCollectErrorLogs(true);
    useErrorLogStore.getState().clearEntries();
    const { rerender, unmount } = render(<ApiWorkspace active={false} />);
    const emit = () => {
      window.dispatchEvent(new ErrorEvent('error', { message: 'Authorization: Bearer secret1' }));
      window.dispatchEvent(Object.assign(new Event('unhandledrejection'), { reason: 'https://x.test/?q=secret2' }));
    };
    emit();
    expect(useErrorLogStore.getState().entries).toHaveLength(0);
    rerender(<ApiWorkspace active />);
    emit();
    const entries = useErrorLogStore.getState().entries;
    expect(entries.map(entry => entry.source)).toEqual(['promise', 'runtime']);
    expect(JSON.stringify(entries)).not.toContain('secret');
    expect(entries[1].message).toContain('[REDACTED]');
    rerender(<ApiWorkspace active={false} />);
    emit();
    rerender(<ApiWorkspace active />);
    unmount();
    emit();
    expect(useErrorLogStore.getState().entries).toHaveLength(2);
  });

  it('点击右上角环境打开项目全局快速编辑弹窗', async () => {
    const onEnvChange = vi.fn();
    await useRequestStore.getState().setProjectContext({
      projectId: 1,
      moduleId: 2,
      endpointId: 3,
      globalConfig: {
        headers: [],
        variables: [],
        activeEnvironmentId: 'dev',
        environments: [
          { id: 'dev', name: '开发', baseUrl: '', headers: [], variables: [] },
          { id: 'prod', name: '生产', baseUrl: 'https://api.example.com', headers: [], variables: [] },
        ],
      },
    });

    render(<ApiWorkspace onEnvironmentSummaryChange={onEnvChange} />);

    expect(onEnvChange).toHaveBeenLastCalledWith({ visible: true, name: '开发' });

    const shortcut = screen.getByRole('button', { name: '打开环境快速编辑，当前环境：开发' });
    expect(shortcut).toHaveTextContent('环境');
    expect(shortcut).toHaveTextContent('开发');

    fireEvent.click(shortcut);

    const dialog = screen.getByRole('dialog', { name: '项目全局快速编辑' });
    expect(within(dialog).getByText('ProjectGlobalsPanel')).toBeInTheDocument();
  });

  it('按 Escape 关闭项目全局快速编辑弹窗', async () => {
    await useRequestStore.getState().setProjectContext({
      projectId: 1,
      moduleId: 2,
      endpointId: 3,
      globalConfig: {
        headers: [],
        variables: [],
        activeEnvironmentId: 'dev',
        environments: [
          { id: 'dev', name: '开发', baseUrl: '', headers: [], variables: [] },
        ],
      },
    });

    render(<ApiWorkspace />);

    fireEvent.click(screen.getByRole('button', { name: '打开环境快速编辑，当前环境：开发' }));
    expect(screen.getByRole('dialog', { name: '项目全局快速编辑' })).toBeInTheDocument();

    fireEvent.keyDown(document, { key: 'Escape' });

    expect(screen.queryByRole('dialog', { name: '项目全局快速编辑' })).not.toBeInTheDocument();
  });

  it('在工具条以开关形式切换报错收集与忽略证书校验', () => {
    render(<ApiWorkspace />);

    const errorSwitch = screen.getByRole('switch', { name: '报错收集' });
    expect(errorSwitch).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(errorSwitch);
    expect(useSettingsStore.getState().collectErrorLogs).toBe(true);
    expect(errorSwitch).toHaveAttribute('aria-checked', 'true');

    const tlsSwitch = screen.getByRole('switch', { name: '忽略证书校验' });
    expect(tlsSwitch).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(tlsSwitch);
    expect(useSettingsStore.getState().ignoreTlsCertificateErrors).toBe(true);
    expect(tlsSwitch).toHaveAttribute('aria-checked', 'true');
  });

  it.each(['http', 'ws', 'sse'] as const)('%s 协议下可以看到并切换忽略证书校验', async (protocol) => {
    await useRequestStore.getState().loadFrom({ protocol, url: '' });
    render(<ApiWorkspace />);
    expect(screen.getByRole('switch', { name: '忽略证书校验' })).toBeInTheDocument();
  });

  it('可在上下布局与左右并列之间切换，并列时响应在右侧', () => {
    render(<ApiWorkspace />);

    const main = document.querySelector('main');
    const request = screen.getByText('RequestBuilder');
    const response = screen.getByText('ResponseViewer');
    expect(main).toHaveAttribute('data-workspace-layout', 'stacked');
    expect(main).not.toHaveClass('main--side');
    expect(request.compareDocumentPosition(response) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByRole('button', { name: '切换为左右并列布局' })).toHaveTextContent('上下');
    expect(screen.getByRole('separator', { name: '调整请求区与响应区高度' })).toHaveAttribute(
      'aria-orientation',
      'horizontal'
    );

    fireEvent.click(screen.getByRole('button', { name: '切换为左右并列布局' }));

    expect(main).toHaveClass('main--side');
    expect(main).toHaveAttribute('data-workspace-layout', 'side');
    expect(request.compareDocumentPosition(response) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByRole('button', { name: '切换为上下布局' })).toHaveTextContent('左右');
    expect(screen.getByRole('separator', { name: '调整请求区与响应区宽度' })).toHaveAttribute(
      'aria-orientation',
      'vertical'
    );
    expect(localStorage.setItem).toHaveBeenCalledWith('cs.api.workspace-layout', 'side');

    fireEvent.click(screen.getByRole('button', { name: '切换为上下布局' }));

    expect(main).not.toHaveClass('main--side');
    expect(main).toHaveAttribute('data-workspace-layout', 'stacked');
    expect(localStorage.setItem).toHaveBeenCalledWith('cs.api.workspace-layout', 'stacked');
  });

  it('记住上次选择的左右并列布局', () => {
    vi.mocked(localStorage.getItem).mockImplementation((key: string) =>
      key === 'cs.api.workspace-layout' ? 'side' : null
    );

    render(<ApiWorkspace />);

    expect(document.querySelector('main')).toHaveClass('main--side');
    expect(screen.getByRole('button', { name: '切换为上下布局' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('透传 active 状态以实现工作台快捷键隔离，并支持宿主控制侧栏折叠与环境弹窗', async () => {
    const ref = createRef<ApiWorkspaceHandle>();
    await useRequestStore.getState().setProjectContext({
      projectId: 1,
      moduleId: 2,
      endpointId: 3,
      globalConfig: {
        headers: [],
        variables: [],
        activeEnvironmentId: 'prod',
        environments: [
          { id: 'prod', name: '生产', baseUrl: 'https://api.example.com', headers: [], variables: [] },
        ],
      },
    });

    const { rerender } = render(<ApiWorkspace ref={ref} active={false} />);

    expect(screen.getByTestId('request-builder')).toHaveAttribute('data-active', 'false');
    expect(screen.getByTestId('response-viewer')).toHaveAttribute('data-active', 'false');

    rerender(<ApiWorkspace ref={ref} active={true} />);
    expect(screen.getByTestId('request-builder')).toHaveAttribute('data-active', 'true');
    expect(screen.getByTestId('response-viewer')).toHaveAttribute('data-active', 'true');

    const sidebar = document.querySelector('aside.sidebar');
    expect(sidebar).not.toHaveClass('api-sidebar-collapsed');
    act(() => {
      ref.current?.toggleSidebar();
    });
    expect(sidebar).toHaveClass('api-sidebar-collapsed');

    act(() => {
      expect(ref.current?.openEnvironmentQuickEdit()).toBe(true);
    });
    expect(screen.getByRole('dialog', { name: '项目全局快速编辑' })).toBeInTheDocument();

    act(() => {
      ref.current?.closeModals();
    });
    expect(screen.queryByRole('dialog', { name: '项目全局快速编辑' })).not.toBeInTheDocument();
  });
});
