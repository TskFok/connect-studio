import { useCallback } from 'react';
import { useRequestStore } from '../stores/requestStore';
import { useResponseStore } from '../stores/responseStore';
import { buildResolvedUrl, cancelHttpRequest } from '../lib/http';
import { mergeHeaderRecords } from '../lib/projectMerge';
import { SSEParser } from '../lib/sse';
import { persistProjectEndpointIfNeeded } from '../lib/persistProjectEndpoint';
import { appendErrorLog } from '../lib/errorLog';
import { openSSERequest } from '../lib/sseRequest';
import type { SSERawEvent } from '../types';
import { useSettingsStore } from '../stores/settingsStore';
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
      const requestId = crypto.randomUUID();
      session.cleanup = () => cancelHttpRequest(requestId).then(() => undefined);
      const parser = new SSEParser();
      const receive = (event: SSERawEvent) => {
        if (!signal.aborted) useResponseStore.getState().addStreamMessage({
          direction: 'in', timestamp: Date.now(), content: event.data ?? '', event: event.event,
        });
      };
      try {
        await openSSERequest({
          requestId,
          url: fullUrl,
          headers,
          ignoreTlsCertificateErrors: useSettingsStore.getState().ignoreTlsCertificateErrors,
          onEvent: (event) => {
            // 取消可能先于 Rust 登记请求到达，收到后续事件时再补发一次。
            if (signal.aborted) {
              void cancelHttpRequest(requestId).catch(() => undefined);
              return;
            }
            if (event.event === 'open') session.connected(event.status);
            else if (event.event === 'chunk') {
              session.touch();
              parser.parse(event.text, receive);
            } else parser.flush(receive);
          },
        });
      } finally {
        session.cleanup = undefined;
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
