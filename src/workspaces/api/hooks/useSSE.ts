import { useCallback } from 'react';
import { useRequestStore } from '../stores/requestStore';
import { useResponseStore } from '../stores/responseStore';
import { buildResolvedUrl } from '../lib/http';
import { mergeHeaderRecords } from '../lib/projectMerge';
import { SSEParser } from '../lib/sse';
import { persistProjectEndpointIfNeeded } from '../lib/persistProjectEndpoint';
import { appendErrorLog } from '../lib/errorLog';
import { openSSERequest } from '../lib/sseRequest';
import type { SSERawEvent } from '../types';
import { StreamSession } from './streamSession';

function cancelled(signal: AbortSignal, error: unknown) {
  if (signal.aborted || error === 'Request cancelled') return true;
  if (!error || typeof error !== 'object') return false;
  return ('name' in error && error.name === 'AbortError') ||
    ('message' in error && error.message === 'Request cancelled');
}

export function useSSE() {
  const connect = useCallback(async () => {
    const { url, getResolvedForSend } = useRequestStore.getState();
    if (!url.trim()) return;
    const resolved = getResolvedForSend();
    const session = new StreamSession('sse', url);
    const { signal } = session;
    const fullUrl = buildResolvedUrl(resolved);
    let error: string | undefined;
    try {
      await persistProjectEndpointIfNeeded();
      if (signal.aborted) return;
      const headers = mergeHeaderRecords({ Accept: 'text/event-stream' }, resolved.headers);
      const response = await openSSERequest(fullUrl, headers, signal);
      if (signal.aborted) return;
      if (response.status >= 400) throw new Error(`HTTP ${response.status}: ${response.statusText}`);
      session.connected(response.status);
      if (!response.body) return;

      const reader = response.body.getReader();
      // 某些流不会随 fetch 的 signal 中断挂起的 read，显式释放读取端。
      session.cleanup = () => reader.cancel().catch(() => {
        // 插件可能已在 signal.abort 时关闭读取端。
      });
      const decoder = new TextDecoder();
      const parser = new SSEParser();
      const receive = (event: SSERawEvent) => {
        if (!signal.aborted) useResponseStore.getState().addStreamMessage({
          direction: 'in', timestamp: Date.now(), content: event.data ?? '', event: event.event,
        });
      };
      try {
        while (!signal.aborted) {
          const { done, value } = await reader.read();
          if (signal.aborted) return;
          if (done) break;
          session.touch();
          parser.parse(decoder.decode(value, { stream: true }), receive);
        }
        parser.parse(decoder.decode(), receive);
        parser.flush(receive);
      } finally {
        session.cleanup = undefined;
        reader.releaseLock();
      }
    } catch (err) {
      if (!cancelled(signal, err)) {
        appendErrorLog('sse', err, { originalUrl: url, resolvedUrl: fullUrl });
        error = err instanceof Error ? err.message : String(err);
      }
    } finally {
      await session.finish(error);
    }
  }, []);

  const disconnect = useCallback((options?: { discardHistory?: boolean }) =>
    StreamSession.active('sse')?.finish(undefined, options), []);
  return { connect, disconnect };
}
