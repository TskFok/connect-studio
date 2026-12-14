import { useCallback } from 'react';
import WebSocket from '@tauri-apps/plugin-websocket';
import { useRequestStore } from '../stores/requestStore';
import { useResponseStore } from '../stores/responseStore';
import { buildResolvedUrl } from '../lib/http';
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
      const ws = Object.keys(resolved.headers).length
        ? await WebSocket.connect(fullUrl, { headers: resolved.headers })
        : await WebSocket.connect(fullUrl);
      if (session.signal.aborted) {
        await ws.disconnect();
        return;
      }
      session.send = message => ws.send(message);
      let removeListener: (() => void) | undefined;
      let remoteClosed = false;
      session.cleanup = async () => {
        removeListener?.();
        if (!remoteClosed) await ws.disconnect();
      };
      removeListener = ws.addListener((msg) => {
        if (session.signal.aborted) return;
        if (msg.type === 'Close') {
          remoteClosed = true;
          void session.finish();
          return;
        }
        session.touch();
        useResponseStore.getState().addStreamMessage({
          direction: 'in', timestamp: Date.now(),
          content: typeof msg === 'string' ? msg : JSON.stringify(msg),
        });
      });
      session.connected();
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
