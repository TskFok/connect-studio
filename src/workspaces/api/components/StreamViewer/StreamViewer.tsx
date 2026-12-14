import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { useCopyText } from '../../hooks/useCopyText';
import { buildErrorLogCopyText, formatErrorTime } from '../../lib/errorLogText';
import { parseResponseJson } from '../../lib/responseJson';
import type { StreamMessage } from '../../types';
import { ResponseJsonView } from '../ResponseViewer/ResponseJsonView';
import { jsonSyntaxStyles } from '../ResponseViewer/jsonSyntaxStyles';
import { useResponseStore } from '../../stores/responseStore';
import { useErrorLogStore } from '../../stores/errorLogStore';
import { useSettingsStore } from '../../stores/settingsStore';
import { IconResponseAreaCollapse, IconResponseAreaExpand } from '../responseAreaToggleIcons';
import { FastTooltip } from '../FastTooltip/FastTooltip';

const StreamRow = memo(function StreamRow({ message }: { message: StreamMessage }) {
  let parsed: unknown;
  try {
    parsed = parseResponseJson(message.content);
  } catch {
    // 普通文本消息按原文展示。
  }
  return (
    <div className={`stream-msg stream-msg-${message.direction}`}>
      <span className="msg-time">{new Date(message.timestamp).toTimeString().slice(0, 8)}</span>
      <span className="msg-dir">{message.direction === 'in' ? '←' : '→'}</span>
      {message.event && <span className="msg-event">{message.event}</span>}
      <div className="msg-content">
        {parsed != null ? (
          <ResponseJsonView data={parsed} style={jsonSyntaxStyles} />
        ) : (
          <pre>{message.content}</pre>
        )}
      </div>
    </div>
  );
});

function StreamMessages({ messages }: { messages: StreamMessage[] }) {
  const container = useRef<HTMLDivElement>(null);
  const list = useVirtualizer({
    count: messages.length,
    getScrollElement: () => container.current,
    getItemKey: useCallback((index: number) => messages[index].id, [messages]),
    estimateSize: () => 96,
    gap: 12,
    overscan: 5,
    anchorTo: 'end',
    followOnAppend: true,
  });
  useLayoutEffect(() => {
    if (container.current?.clientHeight) list.scrollToEnd();
  }, [list]);

  // 虚拟列表按消息 ID 缓存高度，长连接裁剪旧消息后也要分批释放旧的测量值。
  useEffect(() => {
    const cache = list.itemSizeCache;
    if (cache.size <= messages.length + 128) return;
    const retained = new Set(messages.map(message => message.id));
    for (const key of cache.keys()) {
      if (typeof key === 'string' && !retained.has(key)) cache.delete(key);
    }
  }, [list, messages]);

  const items = list.getVirtualItems();
  return (
    <div ref={container} className="stream-messages">
      {!messages.length ? (
        <p className="muted">暂无消息</p>
      ) : !items.length ? (
        // 隐藏面板和无布局环境没有可测量的视口，仍限制挂载数量。
        messages.slice(-12).map(message => <StreamRow key={message.id} message={message} />)
      ) : (
        <div style={{ position: 'relative', height: list.getTotalSize() }}>
          {items.map(item => (
            <div
              key={item.key}
              data-index={item.index}
              ref={list.measureElement}
              style={{ position: 'absolute', top: 0, width: '100%', transform: `translateY(${item.start}px)` }}
            >
              <StreamRow message={messages[item.index]} />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export type StreamViewerProps = {
  responseExpanded?: boolean;
  onToggleResponseExpand?: () => void;
};

export function StreamViewer({
  responseExpanded = false,
  onToggleResponseExpand,
}: StreamViewerProps = {}) {
  const [activeTab, setActiveTab] = useState<'messages' | 'errors'>('messages');
  const { connected, messages, droppedCount, loading, error } = useResponseStore(s => s.stream);
  const errorLogs = useErrorLogStore((s) => s.entries);
  const clearErrorLogs = useErrorLogStore((s) => s.clearEntries);
  const collectErrorLogs = useSettingsStore((s) => s.collectErrorLogs);
  const logText = useMemo(() => activeTab === 'errors' ? buildErrorLogCopyText(errorLogs) : '', [activeTab, errorLogs]);
  const { copyHint, handleCopyClipboard } = useCopyText(logText, activeTab);

  return (
    <div className="stream-viewer">
      <div className="stream-viewer-toolbar">
        <div className="response-tabs">
          <button
            type="button"
            className={`response-tab ${activeTab === 'messages' ? 'active' : ''}`}
            onClick={() => setActiveTab('messages')}
          >
            消息
          </button>
          <button
            type="button"
            className={`response-tab ${activeTab === 'errors' ? 'active' : ''}`}
            onClick={() => setActiveTab('errors')}
          >
            错误日志 ({errorLogs.length})
          </button>
        </div>
        {activeTab === 'errors' && (
          <button
            type="button"
            className="response-log-clear-btn"
            disabled={!logText}
            onClick={() => void handleCopyClipboard()}
          >
            {copyHint && logText ? '已复制' : '复制日志'}
          </button>
        )}
        {activeTab === 'errors' && errorLogs.length > 0 && (
          <button type="button" className="response-log-clear-btn" onClick={clearErrorLogs}>
            清空日志
          </button>
        )}
        {onToggleResponseExpand && (
          <FastTooltip
            label={responseExpanded ? '收起响应区，恢复请求区高度' : '展开响应区至右侧可用高度'}
          >
            <button
              type="button"
              className={`response-copy-body-btn response-expand-area-btn${
                responseExpanded ? ' response-expand-area-btn--active' : ''
              }`}
              onClick={onToggleResponseExpand}
              aria-label={responseExpanded ? '收起响应区' : '展开响应区'}
              aria-pressed={responseExpanded}
            >
              {responseExpanded ? <IconResponseAreaExpand /> : <IconResponseAreaCollapse />}
            </button>
          </FastTooltip>
        )}
      </div>
      <div className="stream-status">
        <span className={connected ? 'status-connected' : 'status-disconnected'}>
          {loading ? '连接中...' : connected ? '已连接' : '未连接'}
        </span>
        <span className="message-count">共 {messages.length} 条消息</span>
        {droppedCount > 0 && <span className="message-count">已自动裁剪 {droppedCount} 条较早消息</span>}
      </div>
      {activeTab === 'messages' ? (
        <>
          {error && (
            <div className="stream-inline-error">
              <p className="error-msg">{error}</p>
            </div>
          )}
          <StreamMessages messages={messages} />
        </>
      ) : (
        <div className="response-errors-panel">
          {!collectErrorLogs ? (
            <div className="response-empty">
              <span className="response-empty-icon">—</span>
              <p>报错收集已关闭，请先在顶部开启“报错收集”开关。</p>
            </div>
          ) : errorLogs.length === 0 ? (
            <div className="response-empty">
              <span className="response-empty-icon">—</span>
              <p>暂无错误日志</p>
            </div>
          ) : (
            <div className="response-error-log-list">
              {errorLogs.map((log) => (
                <article key={log.id} className="response-error-log-item">
                  <header className="response-error-log-head">
                    <span className="response-error-log-time">{formatErrorTime(log.timestamp)}</span>
                    <span className="response-error-log-source">{log.source.toUpperCase()}</span>
                  </header>
                  <p className="response-error-log-message">
                    {log.name ? `${log.name}: ` : ''}
                    {log.message}
                  </p>
                  {log.detail && <pre className="response-error-log-detail">{log.detail}</pre>}
                  {log.stack && <pre className="response-error-log-stack">{log.stack}</pre>}
                  {log.context && Object.keys(log.context).length > 0 && (
                    <pre className="response-error-log-context">{JSON.stringify(log.context, null, 2)}</pre>
                  )}
                </article>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
