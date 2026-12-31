import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { useCopyText } from '../../hooks/useCopyText';
import { buildErrorLogCopyText } from '../../lib/errorLogText';
import { parseResponseJson } from '../../lib/responseJson';
import type { StreamMessage } from '../../types';
import { ResponseJsonView } from '../ResponseViewer/ResponseJsonView';
import { jsonSyntaxStyles } from '../ResponseViewer/jsonSyntaxStyles';
import { useResponseStore } from '../../stores/responseStore';
import { useErrorLogStore } from '../../stores/errorLogStore';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { cn } from '@/lib/utils';
import { mutedTextClass } from '../classNames';
import { ErrorLogList, ExpandResponseButton } from '../ResponsePanelParts';

const StreamRow = memo(function StreamRow({ message }: { message: StreamMessage }) {
  let parsed: unknown;
  try {
    parsed = parseResponseJson(message.content);
  } catch {
    // 普通文本消息按原文展示。
  }
  const incoming = message.direction === 'in';
  return (
    <div
      data-stream-message={message.direction}
      className={cn(
        'rounded-md border-l-[3px] px-3 py-2.5 text-[13px]',
        incoming ? 'border-primary bg-accent' : 'border-success bg-success-soft'
      )}
    >
      <span className="mr-2 text-[11px] text-muted-foreground">{new Date(message.timestamp).toTimeString().slice(0, 8)}</span>
      <span className="mr-2 font-semibold">{incoming ? '←' : '→'}</span>
      {message.event && (
        <Badge variant="outline" className="bg-surface-muted font-medium text-muted-foreground">{message.event}</Badge>
      )}
      <div className="mt-1.5 break-words">
        {parsed != null ? (
          <ResponseJsonView data={parsed} style={jsonSyntaxStyles} />
        ) : (
          <pre className="overflow-x-auto rounded-md border border-border bg-surface-subtle p-2 font-mono text-xs">{message.content}</pre>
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
    <div ref={container} className="min-h-0 flex-1 overflow-y-auto overscroll-none p-3">
      {!messages.length ? (
        <p className={mutedTextClass}>暂无消息</p>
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
  const logText = useMemo(() => activeTab === 'errors' ? buildErrorLogCopyText(errorLogs) : '', [activeTab, errorLogs]);
  const { copyHint, handleCopyClipboard } = useCopyText(logText, activeTab);

  return (
    <Tabs
      className="flex min-h-0 flex-1 flex-col overflow-auto overscroll-none"
      value={activeTab}
      onValueChange={(value) => setActiveTab(value as typeof activeTab)}
    >
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border bg-surface-subtle px-4 py-2.5">
        <TabsList className="mr-auto" aria-label="流式响应">
          <TabsTrigger value="messages">消息</TabsTrigger>
          <TabsTrigger value="errors">错误日志 ({errorLogs.length})</TabsTrigger>
        </TabsList>
        {activeTab === 'errors' && (
          <Button variant="outline" size="compact" disabled={!logText} onClick={() => void handleCopyClipboard()}>
            {copyHint && logText ? '已复制' : '复制日志'}
          </Button>
        )}
        {activeTab === 'errors' && errorLogs.length > 0 && (
          <Button variant="outline" size="compact" onClick={clearErrorLogs}>清空日志</Button>
        )}
        <ExpandResponseButton expanded={responseExpanded} onToggle={onToggleResponseExpand} />
      </div>
      <div className="flex shrink-0 items-center gap-4 border-b border-border px-4 py-2 text-xs text-muted-foreground">
        <span className={connected ? 'font-semibold text-success' : undefined}>
          {loading ? '连接中...' : connected ? '已连接' : '未连接'}
        </span>
        <span>共 {messages.length} 条消息</span>
        {droppedCount > 0 && <span>已自动裁剪 {droppedCount} 条较早消息</span>}
      </div>
      <TabsContent value="messages" className="mt-0 flex min-h-0 flex-1 flex-col data-[state=inactive]:hidden">
        {error && (
          <p
            role="alert"
            className="mx-3 mt-3 break-words rounded-lg border border-destructive-border bg-destructive-soft px-3 py-2.5 text-destructive"
          >
            {error}
          </p>
        )}
        <StreamMessages messages={messages} />
      </TabsContent>
      <TabsContent value="errors" className="m-3 rounded-lg border border-border bg-surface">
        <ErrorLogList />
      </TabsContent>
    </Tabs>
  );
}
