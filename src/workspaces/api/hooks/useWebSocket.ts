import { useCallback } from 'react';
import { useRequestStore } from '../stores/requestStore';
import { useResponseStore } from '../stores/responseStore';
import { useSettingsStore } from '../stores/settingsStore';
import { buildResolvedUrl } from '../lib/http';
import { connectWebSocket, formatBinaryMessage } from '../lib/webSocket';
import { persistProjectEndpointIfNeeded } from '../lib/persistProjectEndpoint';
import { appendErrorLog } from '../lib/errorLog';
import { StreamSession } from './streamSession';

export function useWebSocket() {
  const disconnect = useCallback((options?: { discardHistory?: boolean }) =>
    StreamSession.active('ws')?.finish(undefined, options), []);

  const connect = useCallback(async () => {
    const { url, getResolvedForSend } = useRequestStore.getState();
    if (!url.trim()) return;
    const resolved = getResolvedForSend();
    const session = new StreamSession('ws', url);
    const fullUrl = buildResolvedUrl(resolved);
    try {
      await persistProjectEndpointIfNeeded();
      if (session.signal.aborted) return;
      const ws = await connectWebSocket({
        url: fullUrl,
        headers: resolved.headers,
        ignoreTlsCertificateErrors: useSettingsStore.getState().ignoreTlsCertificateErrors,
      });
      if (session.signal.aborted) {
        await ws.disconnect();
        return;
      }
      session.send = ws.send;
      session.cleanup = ws.disconnect;
      session.connected();
      ws.listen((event) => {
        if (session.signal.aborted) return;
        if (event.event === 'close') {
          void session.finish();
          return;
        }
        if (event.event === 'error') {
          appendErrorLog('ws', event.message, { originalUrl: url, resolvedUrl: fullUrl });
          void session.finish(event.message);
          return;
        }
        session.touch();
        // Ping / Pong 只用于保持连接活跃，不属于消息内容。
        if (event.event === 'heartbeat') return;
        useResponseStore.getState().addStreamMessage({
          direction: 'in', timestamp: Date.now(),
          ...(event.event === 'binary'
            ? { content: formatBinaryMessage(event.base64), event: 'Binary' }
            : { content: event.text }),
        });
      });
    } catch (err) {
      if (session.signal.aborted) return;
      appendErrorLog('ws', err, { originalUrl: url, resolvedUrl: fullUrl });
      await session.finish(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const send = useCallback(async (message: string) => {
    const session = StreamSession.active('ws');
    if (!session?.send || !message.trim()) return;
    try {
      session.touch();
      await session.send(message);
      if (session.signal.aborted) return;
      useResponseStore.getState().addStreamMessage({
        direction: 'out', timestamp: Date.now(), content: message,
      });
    } catch (err) {
      if (session.signal.aborted) return;
      appendErrorLog('ws', err, { action: 'send' });
      await session.finish(err instanceof Error ? err.message : String(err));
    }
  }, []);

  return { connect, disconnect, send };
}
