import { discardPendingRequestWrites, pauseRequestWrites } from './lib/requestPersistence';
import { flushSavedEndpointDraft } from './lib/persistProjectEndpoint';
import type { BackupMode } from "../../views/backup";
import { message } from '@tauri-apps/plugin-dialog';
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from 'react';
import { RequestBuilder } from './components/RequestBuilder';
import { ResponseViewer } from './components/ResponseViewer';
import { StreamViewer } from './components/StreamViewer';
import { HistoryPanel } from './components/HistoryPanel';
import { FavoritesPanel } from './components/FavoritesPanel';
import { ProjectTreePanel } from './components/ProjectTreePanel';
import { ProjectGlobalsPanel } from './components/ProjectGlobalsPanel';
import { FastTooltip } from './components/FastTooltip/FastTooltip';
import { useRequestStore } from './stores/requestStore';
import { useResponseStore } from './stores/responseStore';
import { useSettingsStore, IDLE_TIMEOUT_OPTIONS } from './stores/settingsStore';
import { useHttpRequest } from './hooks/useHttpRequest';
import { useWebSocket } from './hooks/useWebSocket';
import { useSSE } from './hooks/useSSE';
import { ApiDialogContext, useEscapeToClose } from './hooks/useEscapeToClose';
import { useProjectEnvironmentEditor } from './hooks/useProjectEnvironmentEditor';
import { setupGlobalErrorCollection } from './lib/errorLog';
import { initDb, getProject } from './lib/db';
import { DEFAULT_PROJECT_ENVIRONMENTS, parseProjectGlobalConfig } from './lib/projectMerge';
import './styles/tokens.css';
import './styles/api-workspace.css';

const SIDEBAR_MIN = 180;
const SIDEBAR_MAX = 480;
const SIDEBAR_DEFAULT = 264;
const SIDEBAR_STORAGE_KEY = 'cs.api.sidebar-width';

const REQUEST_PANEL_MIN = 120;
const REQUEST_PANEL_MAX = 600;
const REQUEST_PANEL_DEFAULT = 280;
const REQUEST_PANEL_STORAGE_KEY = 'cs.api.request-panel-height';
const REQUEST_PANEL_WIDTH_MIN = 320;
const REQUEST_PANEL_WIDTH_MAX = 960;
const REQUEST_PANEL_WIDTH_DEFAULT = 520;
const REQUEST_PANEL_WIDTH_STORAGE_KEY = 'cs.api.request-panel-width';
const WORKSPACE_LAYOUT_STORAGE_KEY = 'cs.api.workspace-layout';
/** 展开响应区时请求区保留高度（与 REQUEST_PANEL_MIN 一致，保证可滚动编辑） */
const REQUEST_PANEL_HEIGHT_WHEN_RESPONSE_EXPANDED = REQUEST_PANEL_MIN;

type WorkspaceLayout = 'stacked' | 'side';

function getInitialWorkspaceLayout(): WorkspaceLayout {
  return localStorage.getItem(WORKSPACE_LAYOUT_STORAGE_KEY) === 'side' ? 'side' : 'stacked';
}

function IconLayoutStacked() {
  return (
    <svg width="14" height="14" viewBox="0 0 14 14" fill="none" aria-hidden>
      <rect x="1" y="1.5" width="12" height="4" rx="1" stroke="currentColor" strokeWidth="1.4" />
      <rect x="1" y="8.5" width="12" height="4" rx="1" stroke="currentColor" strokeWidth="1.4" />
    </svg>
  );
}

function IconLayoutSide() {
  return (
    <svg width="14" height="14" viewBox="0 0 14 14" fill="none" aria-hidden>
      <rect x="1" y="1" width="5" height="12" rx="1" stroke="currentColor" strokeWidth="1.4" />
      <rect x="8" y="1" width="5" height="12" rx="1" stroke="currentColor" strokeWidth="1.4" />
    </svg>
  );
}

export interface ApiWorkspaceEnvironmentSummary {
  visible: boolean;
  name: string;
}

export interface ApiWorkspaceHandle {
  toggleSidebar: () => void;
  openEnvironmentQuickEdit: () => boolean;
  closeModals: () => void;
  flushBackupState: () => Promise<() => void>;
  reload: (mode?: BackupMode) => Promise<void>;
}

export interface ApiWorkspaceProps {
  /** 当前是否处于「接口」工作台，用于隔离全局键盘快捷键 */
  active?: boolean;
  /** 项目树加载后通知顶栏刷新接口总数徽标 */
  onEndpointCountChange?: (count: number) => void;
  /** 项目环境上下文变化时通知宿主顶栏 */
  onEnvironmentSummaryChange?: (summary: ApiWorkspaceEnvironmentSummary) => void;
}

export const ApiWorkspace = forwardRef<ApiWorkspaceHandle, ApiWorkspaceProps>(function ApiWorkspace(
  { active = true, onEndpointCountChange, onEnvironmentSummaryChange },
  ref
) {
  const prevSideTabRef = useRef<'history' | 'favorites' | 'projects'>('projects');
  const [sideTab, setSideTab] = useState<'history' | 'favorites' | 'projects'>('projects');
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [sidebarWidth, setSidebarWidth] = useState(() => {
    const stored = localStorage.getItem(SIDEBAR_STORAGE_KEY);
    if (stored) {
      const w = parseInt(stored, 10);
      if (!Number.isNaN(w) && w >= SIDEBAR_MIN && w <= SIDEBAR_MAX) return w;
    }
    return SIDEBAR_DEFAULT;
  });
  const [requestPanelHeight, setRequestPanelHeight] = useState(() => {
    const stored = localStorage.getItem(REQUEST_PANEL_STORAGE_KEY);
    if (stored) {
      const h = parseInt(stored, 10);
      if (!Number.isNaN(h) && h >= REQUEST_PANEL_MIN && h <= REQUEST_PANEL_MAX) return h;
    }
    return REQUEST_PANEL_DEFAULT;
  });
  const [requestPanelWidth, setRequestPanelWidth] = useState(() => {
    const stored = localStorage.getItem(REQUEST_PANEL_WIDTH_STORAGE_KEY);
    if (stored) {
      const w = parseInt(stored, 10);
      if (!Number.isNaN(w) && w >= REQUEST_PANEL_WIDTH_MIN && w <= REQUEST_PANEL_WIDTH_MAX) return w;
    }
    return REQUEST_PANEL_WIDTH_DEFAULT;
  });
  const [workspaceLayout, setWorkspaceLayout] = useState<WorkspaceLayout>(getInitialWorkspaceLayout);
  const [responseAreaExpanded, setResponseAreaExpanded] = useState(false);
  const responseAreaExpandedRef = useRef(false);
  const workspaceLayoutRef = useRef(workspaceLayout);
  const savedRequestPanelHeightRef = useRef<number | null>(null);
  const requestPanelHeightRef = useRef(requestPanelHeight);
  requestPanelHeightRef.current = requestPanelHeight;
  workspaceLayoutRef.current = workspaceLayout;
  useEffect(() => {
    responseAreaExpandedRef.current = responseAreaExpanded;
  }, [responseAreaExpanded]);

  const sidebarResize = useRef<{
    handle: HTMLDivElement;
    startX: number;
    startWidth: number;
  } | null>(null);
  const isRequestPanelResizing = useRef(false);
  const mainRef = useRef<HTMLElement>(null);
  const protocol = useRequestStore((s) => s.protocol);
  const setProtocol = useRequestStore((s) => s.setProtocol);
  const { context: environmentEditor, selectEnvironmentProject, discardEnvironmentDraft } = useProjectEnvironmentEditor();
  const { projectId: environmentProjectId, config: projectGlobalConfig, flush: flushEnvironmentEditor } = environmentEditor;
  const showProjectGlobalsPage =
    useRequestStore((s) => s.mainWorkspace === 'project_settings' && s.currentProjectId != null);
  const [projectGlobalsQuickEditOpen, setProjectGlobalsQuickEditOpen] = useState(false);
  const streamConnected = useResponseStore((s) => s.stream.connected);
  const responseMode = useResponseStore((s) => s.mode);
  const projectEnvironments =
    environmentProjectId != null && projectGlobalConfig
      ? projectGlobalConfig.environments?.length
        ? projectGlobalConfig.environments
        : DEFAULT_PROJECT_ENVIRONMENTS
      : [];
  const activeProjectEnvironmentId =
    projectGlobalConfig?.activeEnvironmentId &&
    projectEnvironments.some((env) => env.id === projectGlobalConfig.activeEnvironmentId)
      ? projectGlobalConfig.activeEnvironmentId
      : projectEnvironments[0]?.id ?? '';
  const activeProjectEnvironmentName =
    projectEnvironments.find((env) => env.id === activeProjectEnvironmentId)?.name ??
    projectEnvironments[0]?.name ??
    '默认环境';
  const showProjectEnvironmentShortcut =
    environmentProjectId != null && projectGlobalConfig != null && projectEnvironments.length > 0;

  const { send: sendHttp, cancel: cancelHttp } = useHttpRequest();
  const { connect: connectWs, disconnect: disconnectWs, send: sendWs } = useWebSocket();
  const { connect: connectSse, disconnect: disconnectSse } = useSSE();

  useEffect(() => {
    initDb().catch((err) => {
      console.error('initDb', err);
    });
  }, []);

  useEffect(() => setupGlobalErrorCollection(() => active), [active]);

  useEffect(() => {
    onEnvironmentSummaryChange?.({
      visible: showProjectEnvironmentShortcut,
      name: activeProjectEnvironmentName,
    });
  }, [showProjectEnvironmentShortcut, activeProjectEnvironmentName, onEnvironmentSummaryChange]);

  useEffect(() => {
    const prev = prevSideTabRef.current;
    prevSideTabRef.current = sideTab;
    if (prev === 'projects' && sideTab !== 'projects') {
      void useRequestStore.getState().flushProjectGlobalsDraft();
      void selectEnvironmentProject(null);
    }
  }, [sideTab, selectEnvironmentProject]);

  const idleTimeoutMs = useSettingsStore((s) => s.idleTimeoutMs);
  const setIdleTimeoutMs = useSettingsStore((s) => s.setIdleTimeoutMs);
  const collectErrorLogs = useSettingsStore((s) => s.collectErrorLogs);
  const setCollectErrorLogs = useSettingsStore((s) => s.setCollectErrorLogs);
  const ignoreTlsCertificateErrors = useSettingsStore((s) => s.ignoreTlsCertificateErrors);
  const setIgnoreTlsCertificateErrors = useSettingsStore((s) => s.setIgnoreTlsCertificateErrors);

  const closeProjectGlobalsQuickEdit = useCallback(() => {
    setProjectGlobalsQuickEditOpen(false);
    void flushEnvironmentEditor();
  }, [flushEnvironmentEditor]);

  const quickDialog = useEscapeToClose(projectGlobalsQuickEditOpen, closeProjectGlobalsQuickEdit, active);
  const dialogClosers = useRef(new Set<() => void>());
  const [restoreVersion, setRestoreVersion] = useState(0);

  useEffect(() => {
    if (!showProjectEnvironmentShortcut) {
      setProjectGlobalsQuickEditOpen(false);
    }
  }, [showProjectEnvironmentShortcut]);

  useImperativeHandle(
    ref,
    () => ({
      toggleSidebar: () => setSidebarCollapsed((c) => !c),
      openEnvironmentQuickEdit: () => {
        if (!showProjectEnvironmentShortcut) return false;
        setProjectGlobalsQuickEditOpen(true);
        return true;
      },
      async flushBackupState() {
        await initDb();
        const resume = await pauseRequestWrites();
        try {
          const requestSaved = await useRequestStore.getState().flushProjectGlobalsDraft();
          const environmentSaved = await flushEnvironmentEditor();
          if (!requestSaved || !environmentSaved) throw new Error("接口项目全局配置保存失败。");
          await flushSavedEndpointDraft();
          return resume;
        } catch (error) {
          resume();
          throw error;
        }
      },
      async reload(mode = "merge") {
        const response = useResponseStore.getState();
        if (mode === "replace") {
          discardPendingRequestWrites();
          const cleanup = Promise.all([
            cancelHttp({ all: true }),
            disconnectWs({ discardHistory: true }),
            disconnectSse({ discardHistory: true }),
          ]);
          // 常规关闭弹窗和 newRequest 都会保存旧环境。覆盖后直接丢弃，并重建局部编辑状态。
          setProjectGlobalsQuickEditOpen(false);
          discardEnvironmentDraft();
          useRequestStore.setState(useRequestStore.getInitialState(), true);
          response.reset('http');
          setRestoreVersion(version => version + 1);
          await cleanup;
        }
        response.refreshProjects();
        response.refreshFavorites();
        response.refreshHistory();
      },
      closeModals: () => {
        if (projectGlobalsQuickEditOpen) closeProjectGlobalsQuickEdit();
        dialogClosers.current.forEach(close => close());
      },
    }),
    [showProjectEnvironmentShortcut, projectGlobalsQuickEditOpen, closeProjectGlobalsQuickEdit,
      flushEnvironmentEditor, discardEnvironmentDraft, cancelHttp, disconnectWs, disconnectSse]
  );

  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      if (sidebarResize.current) {
        const { startX, startWidth } = sidebarResize.current;
        const w = Math.max(SIDEBAR_MIN, Math.min(SIDEBAR_MAX, startWidth + e.clientX - startX));
        setSidebarWidth(w);
        localStorage.setItem(SIDEBAR_STORAGE_KEY, String(w));
      }
      if (isRequestPanelResizing.current && mainRef.current) {
        const rect = mainRef.current.getBoundingClientRect();
        if (workspaceLayoutRef.current === 'side') {
          const maxW = Math.min(REQUEST_PANEL_WIDTH_MAX, rect.width - 160);
          const newW = Math.max(
            REQUEST_PANEL_WIDTH_MIN,
            Math.min(maxW, e.clientX - rect.left - 8)
          );
          setRequestPanelWidth(newW);
          localStorage.setItem(REQUEST_PANEL_WIDTH_STORAGE_KEY, String(newW));
        } else if (!responseAreaExpandedRef.current) {
          const maxH = rect.height - 80;
          const newH = Math.max(
            REQUEST_PANEL_MIN,
            Math.min(maxH, e.clientY - rect.top - 8)
          );
          setRequestPanelHeight(newH);
          localStorage.setItem(REQUEST_PANEL_STORAGE_KEY, String(newH));
        }
      }
    };
    const onUp = () => {
      sidebarResize.current?.handle.classList.remove('is-dragging');
      sidebarResize.current = null;
      isRequestPanelResizing.current = false;
      document.body.style.cursor = '';
      document.body.style.userSelect = '';
    };
    document.addEventListener('mousemove', onMove);
    document.addEventListener('mouseup', onUp);
    window.addEventListener('blur', onUp);
    return () => {
      document.removeEventListener('mousemove', onMove);
      document.removeEventListener('mouseup', onUp);
      window.removeEventListener('blur', onUp);
      onUp();
    };
  }, []);

  const toggleWorkspaceLayout = useCallback(() => {
    setWorkspaceLayout((current) => {
      const next: WorkspaceLayout = current === 'side' ? 'stacked' : 'side';
      localStorage.setItem(WORKSPACE_LAYOUT_STORAGE_KEY, next);
      return next;
    });
  }, []);

  const sideBySide = workspaceLayout === 'side';

  const toggleResponseAreaExpand = useCallback(() => {
    setResponseAreaExpanded((exp) => {
      if (!exp) {
        savedRequestPanelHeightRef.current = requestPanelHeightRef.current;
        setRequestPanelHeight(REQUEST_PANEL_HEIGHT_WHEN_RESPONSE_EXPANDED);
        return true;
      }
      const restore =
        savedRequestPanelHeightRef.current != null
          ? savedRequestPanelHeightRef.current
          : REQUEST_PANEL_DEFAULT;
      const clamped = Math.max(REQUEST_PANEL_MIN, Math.min(REQUEST_PANEL_MAX, restore));
      setRequestPanelHeight(clamped);
      localStorage.setItem(REQUEST_PANEL_STORAGE_KEY, String(clamped));
      return false;
    });
  }, []);

  useEffect(() => {
    useResponseStore.setState({
      mode: protocol === 'http' ? 'http' : 'stream',
    });
  }, [protocol]);

  const prevProtocol = useRef(protocol);
  useEffect(() => {
    if (prevProtocol.current === 'ws' && protocol !== 'ws') {
      void disconnectWs();
    }
    if (prevProtocol.current === 'sse' && protocol !== 'sse') {
      void disconnectSse();
    }
    prevProtocol.current = protocol;
  }, [protocol, disconnectWs, disconnectSse]);

  const wsConnected = streamConnected && protocol === 'ws';
  const sseConnected = streamConnected && protocol === 'sse';

  const newRequest = useRequestStore((s) => s.newRequest);
  const newEndpointDraft = useRequestStore((s) => s.newEndpointDraft);

  const handleNewRequest = () => {
    const target = sideTab === 'projects' ? useRequestStore.getState().newEndpointTargetModule : null;
    if (sideTab === 'projects' && !target) {
      void message('请先点击项目树中的模块名称，再点「+ 新建」。如需临时请求，可在「历史」或「收藏」页新建。', {
        title: 'Connect Studio', kind: 'info',
      });
      return;
    }
    if (wsConnected) void disconnectWs();
    if (sseConnected) void disconnectSse();
    void (async () => {
      if (!(await selectEnvironmentProject(null))) return;
      if (target) {
        await useRequestStore.getState().flushProjectGlobalsDraft();
        const proj = await getProject(target.projectId);
        const cfg = proj
          ? parseProjectGlobalConfig(proj.global_config)
          : { headers: [], variables: [] };
        await newEndpointDraft({
          projectId: target.projectId,
          moduleId: target.moduleId,
          endpointId: null,
          globalConfig: cfg,
        });
        useResponseStore.getState().setPendingTreeExpand({
          projectId: target.projectId,
          moduleId: target.moduleId,
        });
      } else {
        await newRequest();
      }
    })();
  };

  return (
    <div
      className="api-workspace-root"
      onContextMenu={(e) => e.preventDefault()}
    >
      {projectGlobalsQuickEditOpen && showProjectEnvironmentShortcut && (
        <div className="modal-overlay api-modal-overlay" role="presentation" onClick={closeProjectGlobalsQuickEdit}>
          <div
            ref={quickDialog}
            className="modal-dialog project-globals-quick-dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby="project-globals-quick-title"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="project-globals-quick-head">
              <div>
                <h2 id="project-globals-quick-title" className="project-globals-quick-title">
                  项目全局快速编辑
                </h2>
                <p className="project-globals-quick-subtitle">
                  当前环境：{activeProjectEnvironmentName}
                </p>
              </div>
              <button
                type="button"
                className="project-globals-quick-close"
                onClick={closeProjectGlobalsQuickEdit}
                aria-label="关闭项目全局快速编辑"
              >
                ×
              </button>
            </div>
            <div className="project-globals-quick-body">
              <ProjectGlobalsPanel
                key={environmentProjectId}
                context={environmentEditor}
                keyboardShortcutsEnabled={active}
              />
            </div>
          </div>
        </div>
      )}

      <ApiDialogContext.Provider key={restoreVersion} value={{ active, closers: dialogClosers.current }}>
        <aside
          className={`sidebar${sidebarCollapsed ? ' api-sidebar-collapsed' : ''}`}
          style={{ width: sidebarWidth, minWidth: sidebarWidth, maxWidth: sidebarWidth }}
        >
          <div className="sidebar-tabs">
            <div className="cs-segmented sidebar-tabs-left" role="group" aria-label="接口侧栏">
              {([['projects', '项目'], ['history', '历史'], ['favorites', '收藏']] as const).map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  className={sideTab === value ? 'is-on' : undefined}
                  aria-pressed={sideTab === value}
                  onClick={() => setSideTab(value)}
                >
                  {label}
                </button>
              ))}
            </div>
            <FastTooltip label="新建请求">
              <button type="button" className="sidebar-new-request-btn" onClick={handleNewRequest}>
                + 新建
              </button>
            </FastTooltip>
          </div>
          {sideTab === 'projects' && (
            <ProjectTreePanel
              workspaceActive={active}
              onSelectEnvironmentProject={selectEnvironmentProject}
              onEndpointCountChange={onEndpointCountChange}
            />
          )}
          {sideTab === 'history' && <HistoryPanel protocol={protocol} />}
          {sideTab === 'favorites' && <FavoritesPanel protocol={protocol} />}
        </aside>
        <div
          className={`cs-side-resizer sidebar-resizer${sidebarCollapsed ? ' api-sidebar-collapsed' : ''}`}
          onMouseDown={(e) => {
            if (e.button !== 0) return;
            e.preventDefault();
            sidebarResize.current = {
              handle: e.currentTarget,
              startX: e.clientX,
              startWidth: sidebarWidth,
            };
            e.currentTarget.classList.add('is-dragging');
            document.body.style.cursor = 'col-resize';
            document.body.style.userSelect = 'none';
          }}
          role="separator"
          aria-label="调整侧边栏宽度"
          aria-orientation="vertical"
        />
        <div className="cs-sheet api-sheet">
          <header className="app-header">
            <div className="cs-segmented protocol-tabs" role="group" aria-label="请求协议">
              {([['http', 'HTTP'], ['ws', 'WebSocket'], ['sse', 'SSE']] as const).map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  className={protocol === value ? 'is-on' : undefined}
                  aria-pressed={protocol === value}
                  onClick={() => setProtocol(value)}
                >
                  {label}
                </button>
              ))}
            </div>
            <div className="header-actions">
              {showProjectEnvironmentShortcut && (
                <button
                  type="button"
                  className="environment-shortcut-button"
                  onClick={() => setProjectGlobalsQuickEditOpen(true)}
                  aria-label={`打开环境快速编辑，当前环境：${activeProjectEnvironmentName}`}
                >
                  <span className="environment-shortcut-text">环境</span>
                  <span className="environment-shortcut-current">{activeProjectEnvironmentName}</span>
                </button>
              )}
              <FastTooltip label="开启后收集错误细节；请求头值、URL 查询值和消息载荷会脱敏">
                <label className={`error-collect-label ${collectErrorLogs ? 'is-active' : ''}`}>
                  <input
                    type="checkbox"
                    role="switch"
                    aria-label="报错收集"
                    aria-checked={collectErrorLogs}
                    className="error-collect-checkbox"
                    checked={collectErrorLogs}
                    onChange={(e) => setCollectErrorLogs(e.target.checked)}
                  />
                  <span className="error-collect-switch" aria-hidden="true">
                    <span className="error-collect-switch-thumb" />
                  </span>
                  <span className="error-collect-text">报错收集</span>
                  <span className="error-collect-state" aria-hidden="true">
                    {collectErrorLogs ? '开' : '关'}
                  </span>
                </label>
              </FastTooltip>
              {protocol === 'http' && (
                <FastTooltip label="仅用于受信任的调试环境；开启后会忽略过期、自签名及主机名不匹配等证书错误">
                  <label
                    className={`error-collect-label ${ignoreTlsCertificateErrors ? 'is-active' : ''}`}
                  >
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label="忽略证书校验"
                      aria-checked={ignoreTlsCertificateErrors}
                      className="error-collect-checkbox"
                      checked={ignoreTlsCertificateErrors}
                      onChange={(e) => setIgnoreTlsCertificateErrors(e.target.checked)}
                    />
                    <span className="error-collect-switch" aria-hidden="true">
                      <span className="error-collect-switch-thumb" />
                    </span>
                    <span className="error-collect-text">忽略证书</span>
                    <span className="error-collect-state" aria-hidden="true">
                      {ignoreTlsCertificateErrors ? '开' : '关'}
                    </span>
                  </label>
                </FastTooltip>
              )}
              {(protocol === 'ws' || protocol === 'sse') && (
                <label className="idle-timeout-label">
                  <span className="idle-timeout-text">空闲超时</span>
                  <FastTooltip label="连接空闲超过此时间将自动断开">
                    <select
                      className="idle-timeout-select"
                      value={idleTimeoutMs}
                      onChange={(e) => setIdleTimeoutMs(Number(e.target.value))}
                    >
                      {IDLE_TIMEOUT_OPTIONS.map((opt) => (
                        <option key={opt.value} value={opt.value}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                  </FastTooltip>
                </label>
              )}
              <FastTooltip label={sideBySide ? '切换为上下布局' : '切换为左右并列，响应在右侧'}>
                <button
                  type="button"
                  className={`theme-toggle-btn layout-toggle-btn${sideBySide ? ' is-side' : ''}`}
                  onClick={toggleWorkspaceLayout}
                  aria-label={sideBySide ? '切换为上下布局' : '切换为左右并列布局'}
                  aria-pressed={sideBySide}
                >
                  <span className="theme-toggle-icon" aria-hidden="true">
                    {sideBySide ? <IconLayoutSide /> : <IconLayoutStacked />}
                  </span>
                  <span className="theme-toggle-text">布局</span>
                  <span className="theme-toggle-state">{sideBySide ? '左右' : '上下'}</span>
                </button>
              </FastTooltip>
            </div>
          </header>
          <main
            ref={mainRef}
            className={`main${sideBySide ? ' main--side' : ''}${
              !sideBySide && responseAreaExpanded ? ' main--response-expanded' : ''
            }`}
            data-workspace-layout={workspaceLayout}
          >
            <div
              className="request-panel-wrapper"
              style={
                sideBySide
                  ? { width: requestPanelWidth }
                  : { height: requestPanelHeight }
              }
            >
              {showProjectGlobalsPage ? (
                <div className="request-panel-main">
                  <ProjectGlobalsPanel
                    keyboardShortcutsEnabled={active && !projectGlobalsQuickEditOpen}
                  />
                </div>
              ) : (
                <div className="request-panel-main">
                  <RequestBuilder
                    onSendHttp={sendHttp}
                    onCancelHttp={cancelHttp}
                    onConnectWs={connectWs}
                    onDisconnectWs={disconnectWs}
                    onConnectSse={connectSse}
                    onDisconnectSse={disconnectSse}
                    onSendWsMessage={wsConnected ? sendWs : undefined}
                    wsConnected={!!wsConnected}
                    sseConnected={!!sseConnected}
                    workspaceActive={active}
                  />
                </div>
              )}
            </div>
            <div
              className="request-response-resizer"
              onMouseDown={(e) => {
                e.preventDefault();
                if (!sideBySide && responseAreaExpanded) return;
                isRequestPanelResizing.current = true;
                document.body.style.cursor = sideBySide ? 'col-resize' : 'row-resize';
                document.body.style.userSelect = 'none';
              }}
              role="separator"
              aria-orientation={sideBySide ? 'vertical' : 'horizontal'}
              aria-label={sideBySide ? '调整请求区与响应区宽度' : '调整请求区与响应区高度'}
            />
            <div className="response-area">
              {responseMode === 'http' ? (
                <ResponseViewer
                  responseExpanded={responseAreaExpanded}
                  onToggleResponseExpand={sideBySide ? undefined : toggleResponseAreaExpand}
                  workspaceActive={active}
                />
              ) : (
                <StreamViewer
                  responseExpanded={responseAreaExpanded}
                  onToggleResponseExpand={sideBySide ? undefined : toggleResponseAreaExpand}
                />
              )}
            </div>
          </main>
        </div>
      </ApiDialogContext.Provider>
    </div>
  );
});
