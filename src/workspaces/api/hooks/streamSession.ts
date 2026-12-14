import { enqueueRequestWrite } from '../lib/requestPersistence';
import { captureStreamHistory } from '../lib/historyFavoritePersist';
import { appendErrorLog } from '../lib/errorLog';
import { currentResponseSignal, useResponseStore } from '../stores/responseStore';
import { useSettingsStore } from '../stores/settingsStore';

let current: StreamSession | undefined;

/** 两个协议共用一个响应区。先同步撤销旧会话的写权限，再异步释放资源和保存原记录。 */
export class StreamSession {
  private readonly view = currentResponseSignal();
  private readonly saveHistory: ReturnType<typeof captureStreamHistory>;
  private readonly controller = new AbortController();
  readonly signal = this.controller.signal;
  private timer?: ReturnType<typeof setInterval>;
  private started = Date.now();
  private lastActivity = this.started;
  private readonly abort = () => { void this.finish(); };
  send?: (message: string) => Promise<void>;
  cleanup?: () => Promise<void>;
  private status?: number;
  private opened = false;

  constructor(private protocol: 'ws' | 'sse', private url: string) {
    void current?.finish();
    current = this;
    this.saveHistory = captureStreamHistory(protocol);
    this.view.addEventListener('abort', this.abort, { once: true });
    const store = useResponseStore.getState();
    store.setStreamState({ connected: false, loading: true, error: undefined });
    store.clearStreamMessages();
  }

  static active(protocol: 'ws' | 'sse') {
    return current?.protocol === protocol ? current : undefined;
  }

  touch() {
    this.lastActivity = Date.now();
  }

  connected(status?: number) {
    if (this.signal.aborted) return;
    this.opened = true;
    this.status = status;
    this.started = this.lastActivity = Date.now();
    const { idleTimeoutMs } = useSettingsStore.getState();
    if (idleTimeoutMs > 0) {
      this.timer = setInterval(() => {
        if (Date.now() - this.lastActivity >= idleTimeoutMs) void this.finish();
      }, 30_000);
    }
    useResponseStore.getState().setStreamState({ connected: true, loading: false });
  }

  async finish(error?: string, options?: { discardHistory?: boolean }) {
    if (current !== this) return;
    current = undefined;
    this.send = undefined;
    this.view.removeEventListener('abort', this.abort);
    clearInterval(this.timer);
    this.controller.abort();
    if (!this.view.aborted) {
      useResponseStore.getState().setStreamState({ connected: false, loading: false, error });
    }
    const elapsed = Date.now() - this.started;
    const report = (err: unknown) => appendErrorLog(this.protocol, err, {
      action: 'disconnect', originalUrl: this.url,
    });
    const cleanup = this.cleanup?.().catch(report);
    this.cleanup = undefined;
    if (!options?.discardHistory && (this.opened || (this.protocol === 'sse' && error === undefined))) {
      await enqueueRequestWrite(() => this.saveHistory(elapsed, this.status), undefined).catch(report);
    }
    await cleanup;
  }
}
