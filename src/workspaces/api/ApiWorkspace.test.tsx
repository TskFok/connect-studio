import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { createRef, type ReactNode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiWorkspace, type ApiWorkspaceHandle } from './ApiWorkspace';
import { useRequestStore } from './stores/requestStore';
import { useSettingsStore } from './stores/settingsStore';

vi.mock('@tauri-apps/plugin-dialog', () => ({
  message: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('./lib/db', () => ({
  initDb: vi.fn().mockResolvedValue(undefined),
  getProject: vi.fn().mockResolvedValue(null),
}));

vi.mock('./lib/errorLog', () => ({
  setupGlobalErrorCollection: vi.fn(),
}));

vi.mock('./hooks/useHttpRequest', () => ({
  useHttpRequest: () => ({ send: vi.fn() }),
}));

vi.mock('./hooks/useWebSocket', () => ({
  useWebSocket: () => ({ connect: vi.fn(), disconnect: vi.fn(), send: vi.fn() }),
}));

vi.mock('./hooks/useSSE', () => ({
  useSSE: () => ({ connect: vi.fn(), disconnect: vi.fn() }),
}));

vi.mock('./components/RequestBuilder', () => ({
  RequestBuilder: ({ workspaceActive }: { workspaceActive?: boolean }) => (
    <div data-testid="request-builder" data-active={String(workspaceActive)}>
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

vi.mock('./components/HistoryPanel', () => ({
  HistoryPanel: () => <div>HistoryPanel</div>,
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
    await useRequestStore.getState().newRequest();
    useSettingsStore.getState().setCollectErrorLogs(false);
    useSettingsStore.getState().setIgnoreTlsCertificateErrors(false);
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
