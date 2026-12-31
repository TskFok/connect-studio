import { buildErrorLogCopyText } from '../../lib/errorLogText';
import { useCopyText } from '../../hooks/useCopyText';
import { formatResponseSize, saveResponse } from '../../lib/responseFile';
import { prepareBody } from '../../lib/responseJson';
import { ignoreShortcut, topDialog } from '../../lib/shortcutScope';
import { useState, useEffect, useRef, useMemo } from 'react';
import { ResponseJsonView } from './ResponseJsonView';
import { jsonSyntaxStyles } from './jsonSyntaxStyles';
import { useResponseStore } from '../../stores/responseStore';
import { useErrorLogStore } from '../../stores/errorLogStore';
import { ArrowDown, ArrowUp, Check, Copy, LoaderCircle, X } from 'lucide-react';
import { Badge, type BadgeProps } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { EmptyNotice, ErrorLogList, ExpandResponseButton } from '../ResponsePanelParts';

function escapeRegex(str: string): string {
  return str.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// 大响应按行渲染，逐行内容不使用共享组件。
const rawBodyClass =
  'm-0 overflow-x-auto overscroll-none whitespace-pre-wrap break-all px-5 py-4 font-mono text-[13px] leading-relaxed';

function HighlightedText({
  text,
  searchQuery,
  contentRef,
  currentMatchLine,
}: {
  text: string;
  searchQuery: string;
  contentRef: React.RefObject<HTMLDivElement | null>;
  currentMatchLine: number;
}) {
  const lines = text.split('\n');
  const query = searchQuery.trim().toLowerCase();

  useEffect(() => {
    if (!contentRef.current || currentMatchLine < 0) return;
    const el = contentRef.current.querySelector(`[data-line="${currentMatchLine}"]`);
    el?.scrollIntoView?.({ block: 'nearest', behavior: 'smooth' });
  }, [currentMatchLine, contentRef]);

  if (!query) {
    return (
      <pre className={rawBodyClass}>
        {lines.map((line, i) => (
          <div key={i} data-line={i}>
            {line || '\n'}
          </div>
        ))}
      </pre>
    );
  }

  const re = new RegExp(`(${escapeRegex(searchQuery)})`, 'gi');
  return (
    <pre className={rawBodyClass}>
      {lines.map((line, i) => {
        const parts = line.split(re);
        const isCurrentLine = i === currentMatchLine;
        return (
          <div
            key={i}
            data-line={i}
            className={isCurrentLine ? 'bg-accent' : undefined}
          >
            {parts.map((part, j) =>
              part.toLowerCase() === query ? (
                <mark key={j} className="rounded-[2px] bg-warning-soft px-px text-foreground">
                  {part}
                </mark>
              ) : (
                part
              )
            )}
            {line === '' ? '\n' : ''}
          </div>
        );
      })}
    </pre>
  );
}

const panelClass = 'mt-0 overflow-hidden rounded-lg border border-border bg-surface';

const COPY_TEXT = {
  headers: { copyLabel: '复制全部响应头', copyTitle: '复制全部响应头到剪贴板', emptyTitle: '无响应头' },
  body: { copyLabel: '复制响应体', copyTitle: '复制响应体到剪贴板', emptyTitle: '无响应体' },
  errors: { copyLabel: '复制错误日志', copyTitle: '复制错误日志到剪贴板', emptyTitle: '无错误日志' },
};

const responseJsonStyles = { ...jsonSyntaxStyles, quotesForFieldNames: true };

function getStatusVariant(status: number): BadgeProps['variant'] {
  if (status >= 200 && status < 300) return 'success';
  if (status >= 300 && status < 400) return 'accent';
  if (status >= 400 && status < 500) return 'warning';
  if (status >= 500) return 'destructive';
  return 'outline';
}

// 宿主为终端壁纸开放了 asset: 图片，预览文档只允许内联样式和嵌入的数据。
const HTML_PREVIEW_PREFIX = `<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'">`;

/** 从响应头中获取 content-type（不区分大小写），可能带参数如 "text/html; charset=utf-8" */
export function getContentTypeFromHeaders(headers: Record<string, string>): string | undefined {
  const key = Object.keys(headers).find((k) => k.toLowerCase() === 'content-type');
  return key ? headers[key] : undefined;
}

export function isHtmlResponse(headers: Record<string, string>): boolean {
  const ct = getContentTypeFromHeaders(headers);
  return ct != null && ct.trim().toLowerCase().startsWith('text/html');
}

export function getTextToCopyFromResponseBody(body: string): string {
  return prepareBody(body).text;
}

export type ResponseViewerProps = {
  /** 响应区是否已拉满主区域下方空间 */
  responseExpanded?: boolean;
  /** 切换展开 / 恢复请求区高度 */
  onToggleResponseExpand?: () => void;
  /** 当前接口工作台是否处于激活态（用于快捷键隔离） */
  workspaceActive?: boolean;
};

export function ResponseViewer({
  responseExpanded = false,
  onToggleResponseExpand,
  workspaceActive = true,
}: ResponseViewerProps = {}) {
  const [activeTab, setActiveTab] = useState<'headers' | 'body' | 'errors'>('body');
  const [htmlViewMode, setHtmlViewMode] = useState<'preview' | 'source'>('preview');
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [currentMatchIndex, setCurrentMatchIndex] = useState(0);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);

  const { http } = useResponseStore();
  const { status, statusText, headers, body, timeMs, loading, error } = http;
  const errorLogs = useErrorLogStore((s) => s.entries);
  const clearErrorLogs = useErrorLogStore((s) => s.clearEntries);

  const { parsed: parsedBody, text: bodyText } = useMemo(() => prepareBody(body), [body]);
  const size = useMemo(() => http.sizeBytes ?? new TextEncoder().encode(body).byteLength, [http.sizeBytes, body]);
  const showAsHtml = !http.truncated && isHtmlResponse(headers) && parsedBody === undefined;
  useEffect(() => {
    if (!showAsHtml) setHtmlViewMode('preview');
  }, [showAsHtml]);

  const textToCopy = useMemo(() => {
    if (activeTab === 'errors') {
      return buildErrorLogCopyText(errorLogs);
    }
    if (activeTab === 'headers') {
      return Object.entries(headers)
        .map(([k, v]) => `${k}: ${v}`)
        .join('\n');
    }
    return bodyText;
  }, [activeTab, headers, bodyText, errorLogs]);

  const searchableText = textToCopy;

  const matchLineIndices = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    if (!query || !searchableText) return [];
    return searchableText
      .split('\n')
      .map((line, i) => (line.toLowerCase().includes(query) ? i : -1))
      .filter((i) => i >= 0);
  }, [searchableText, searchQuery]);

  const matchCount = matchLineIndices.length;

  const { copyHint, handleCopyClipboard } = useCopyText(textToCopy, activeTab);

  useEffect(() => {
    if (!workspaceActive) return;
    const onKeyDown = (e: KeyboardEvent) => {
      const search = e.key.toLowerCase() === 'f' && (e.metaKey || e.ctrlKey);
      if ((!search && e.key !== 'Escape') || ignoreShortcut(e) || topDialog()) return;
      if (search) {
        e.preventDefault();
        setSearchOpen((o) => !o);
        if (!searchOpen) {
          setTimeout(() => searchInputRef.current?.focus(), 0);
        }
      }
      if (e.key === 'Escape') {
        setSearchOpen(false);
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [searchOpen, workspaceActive]);

  useEffect(() => {
    setCurrentMatchIndex(0);
  }, [searchQuery]);

  const goPrev = () => {
    if (matchCount === 0) return;
    setCurrentMatchIndex((i) => (i - 1 + matchCount) % matchCount);
  };

  const goNext = () => {
    if (matchCount === 0) return;
    setCurrentMatchIndex((i) => (i + 1) % matchCount);
  };

  const showSearchableContent = searchOpen && searchQuery.trim() && searchableText;

  if (loading) {
    return (
      <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 text-[13px] text-muted-foreground">
        <LoaderCircle className="h-8 w-8 animate-spin text-primary" />
        <p>请求中...</p>
      </div>
    );
  }

  const headerEntries = Object.entries(headers);
  const { copyLabel, copyTitle, emptyTitle } = COPY_TEXT[activeTab];
  const highlighted = showSearchableContent ? (
    <HighlightedText
      text={searchableText}
      searchQuery={searchQuery}
      contentRef={contentRef}
      currentMatchLine={matchCount > 0 ? matchLineIndices[currentMatchIndex] ?? -1 : -1}
    />
  ) : null;

  return (
    <Tabs
      className="flex min-h-0 flex-1 flex-col overflow-auto overscroll-none"
      value={activeTab}
      onValueChange={(value) => setActiveTab(value as typeof activeTab)}
    >
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border bg-surface-subtle px-4 py-2.5">
        <div className="flex flex-wrap items-center gap-2">
          {status != null && (
            <Badge variant={getStatusVariant(status)}>{status} {statusText}</Badge>
          )}
          {timeMs != null && <Badge variant="secondary">{timeMs} ms</Badge>}
          {!error && (status != null || size > 0) && (
            <Badge variant="secondary" title={`${size} 字节`}>{formatResponseSize(size)}</Badge>
          )}
          {http.truncated && <Badge variant="outline">响应已截断，仅显示和保存已接收部分</Badge>}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <TabsList aria-label="响应内容">
            <TabsTrigger value="headers">Headers</TabsTrigger>
            <TabsTrigger value="body">Body</TabsTrigger>
            <TabsTrigger value="errors">错误日志 ({errorLogs.length})</TabsTrigger>
          </TabsList>
          <Button
            variant="outline"
            size="compact-icon"
            className={copyHint ? 'border-success-border bg-success-soft text-success' : undefined}
            title={textToCopy ? copyTitle : emptyTitle}
            onClick={() => void handleCopyClipboard()}
            disabled={!textToCopy}
            aria-label={copyHint ? '已复制到剪贴板' : copyLabel}
          >
            {copyHint ? <Check /> : <Copy />}
          </Button>
          {activeTab === 'body' && (
            <Button variant="outline" size="compact" disabled={!!error || !size} onClick={() => void saveResponse(http)}>
              保存响应
            </Button>
          )}
          {activeTab === 'errors' && errorLogs.length > 0 && (
            <Button variant="outline" size="compact" onClick={clearErrorLogs}>清空日志</Button>
          )}
          <ExpandResponseButton expanded={responseExpanded} onToggle={onToggleResponseExpand} />
        </div>
      </div>

      {searchOpen && (
        <div className="flex items-center gap-2 border-b border-border bg-surface-subtle px-4 py-2">
          <Input
            ref={searchInputRef}
            size="compact"
            className="flex-1"
            placeholder="搜索..."
            aria-label="搜索响应"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.shiftKey ? goPrev() : goNext();
              }
            }}
          />
          <span className="min-w-12 text-xs text-muted-foreground">
            {searchQuery.trim()
              ? matchCount > 0
                ? `${currentMatchIndex + 1}/${matchCount}`
                : '无结果'
              : ''}
          </span>
          <Button
            variant="outline"
            size="compact-icon"
            title="上一个 (Shift+Enter)"
            aria-label="上一个匹配"
            onClick={goPrev}
            disabled={matchCount === 0}
          >
            <ArrowUp />
          </Button>
          <Button
            variant="outline"
            size="compact-icon"
            title="下一个 (Enter)"
            aria-label="下一个匹配"
            onClick={goNext}
            disabled={matchCount === 0}
          >
            <ArrowDown />
          </Button>
          <Button
            variant="ghost"
            size="compact-icon"
            title="关闭 (Esc)"
            aria-label="关闭搜索"
            onClick={() => setSearchOpen(false)}
          >
            <X />
          </Button>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-auto overscroll-none px-4 py-3" ref={contentRef}>
        <TabsContent value="headers" className={panelClass}>
          {headerEntries.length === 0 ? (
            <EmptyNotice>无响应头</EmptyNotice>
          ) : highlighted ?? (
            <dl className="text-[13px]">
              {headerEntries.map(([key, value]) => (
                <div
                  key={key}
                  className="grid grid-cols-[minmax(160px,1fr)_minmax(0,2fr)] items-center gap-4 border-b border-border px-4 py-2.5 last:border-b-0 even:bg-surface-subtle"
                >
                  <dt className="break-all font-mono text-xs font-medium text-primary">{key}</dt>
                  <dd className="whitespace-pre-wrap break-all">{value}</dd>
                </div>
              ))}
            </dl>
          )}
        </TabsContent>
        <TabsContent value="body" className={panelClass}>
          {error ? (
            <div role="alert" className="m-4 max-w-md rounded-lg border border-destructive-border bg-destructive-soft px-4 py-3 text-destructive">
              <p className="mb-1 font-semibold">请求失败</p>
              <p className="break-words text-[13px] leading-normal">{error}</p>
            </div>
          ) : !body ? (
            <EmptyNotice>空响应体</EmptyNotice>
          ) : showAsHtml ? (
            <Tabs value={htmlViewMode} onValueChange={(value) => setHtmlViewMode(value as typeof htmlViewMode)}>
              <TabsList className="m-2" aria-label="HTML 显示方式">
                <TabsTrigger value="preview">预览</TabsTrigger>
                <TabsTrigger value="source">源代码</TabsTrigger>
              </TabsList>
              <TabsContent value="preview" className="mt-0">
                <iframe
                  title="HTML 预览"
                  srcDoc={HTML_PREVIEW_PREFIX + body}
                  sandbox=""
                  className="block min-h-[300px] w-full border-0"
                />
              </TabsContent>
              <TabsContent value="source" className="mt-0">
                {highlighted ?? <pre className={rawBodyClass}>{body}</pre>}
              </TabsContent>
            </Tabs>
          ) : highlighted ?? (parsedBody != null ? (
            <div className="min-h-[100px] overflow-x-auto overscroll-none p-5 text-[13px]">
              <ResponseJsonView data={parsedBody} style={responseJsonStyles} />
            </div>
          ) : (
            <pre className={rawBodyClass}>{body}</pre>
          ))}
        </TabsContent>
        <TabsContent value="errors" className={panelClass}>
          <ErrorLogList />
        </TabsContent>
      </div>
    </Tabs>
  );
}
