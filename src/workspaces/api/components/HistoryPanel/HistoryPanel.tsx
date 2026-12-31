import { useState } from 'react';
import { Star, X } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { message, confirm } from '@tauri-apps/plugin-dialog';
import { useRequestStore } from '../../stores/requestStore';
import { useResponseStore } from '../../stores/responseStore';
import { clearHistory, deleteHistoryById, addFavorite } from '../../lib/db';
import { refreshFavorites, refreshHistory, useHistoryQuery } from '../../lib/queries';
import { PromptDialog } from '../dialogs/PromptDialog';
import { mutedTextClass, requestItemClass, rowActionClass, rowDangerActionClass, sidePanelClass, sidePanelHeaderClass } from '../classNames';
import { RequestTags } from '../RequestTags';
import type { HistoryItem } from '../../types';
import type { Protocol } from '../../types';

interface HistoryPanelProps {
  protocol: Protocol;
  onRefresh?: () => void;
}

export function HistoryPanel({ protocol, onRefresh }: HistoryPanelProps) {
  const { data: items = [], isPending: loading, isError: loadFailed } = useHistoryQuery(protocol);
  const [favoriteModal, setFavoriteModal] = useState<HistoryItem | null>(null);
  const loadFrom = useRequestStore((s) => s.loadFrom);
  const currentHistoryId = useRequestStore((s) => s.currentHistoryId);
  const setHttpResponse = useResponseStore((s) => s.setHttpResponse);

  const handleClick = (item: HistoryItem) => {
    void (async () => {
      await loadFrom({
        source: { kind: 'history', id: item.id },
        protocol: item.protocol,
        method: item.method ?? undefined,
        url: item.url,
        headers: item.headers ?? undefined,
        params: item.params ?? undefined,
        body: item.body ?? undefined,
        endpointRemark: item.remark ?? '',
      });
      if (item.protocol === 'http' && (item.response_status != null || item.response_headers != null || item.response_body != null)) {
        let headers: Record<string, string> = {};
        if (item.response_headers) {
          try {
            headers = JSON.parse(item.response_headers) as Record<string, string>;
          } catch {
            // ignore parse error
          }
        }
        setHttpResponse({
          status: item.response_status ?? undefined,
          headers,
          body: item.response_body ?? '',
          timeMs: item.response_time_ms ?? undefined,
          loading: false,
        });
      }
      onRefresh?.();
    })();
  };

  const handleClear = async () => {
    const ok = await confirm('确定要清空全部历史记录吗？此操作不可恢复。', {
      title: '确认清空',
      kind: 'warning',
      okLabel: '确定清空',
      cancelLabel: '取消',
    });
    if (!ok) return;
    await clearHistory();
    void refreshHistory();
    onRefresh?.();
  };

  const handleDelete = async (e: React.MouseEvent, id: number) => {
    e.stopPropagation();
    const ok = await confirm('确定要删除这条历史记录吗？', {
      title: '确认删除',
      kind: 'warning',
      okLabel: '确定',
      cancelLabel: '取消',
    });
    if (!ok) return;
    await deleteHistoryById(id);
    void refreshHistory();
    onRefresh?.();
  };

  const handleFavoriteClick = (e: React.MouseEvent, item: HistoryItem) => {
    e.stopPropagation();
    setFavoriteModal(item);
  };

  const handleFavoriteConfirm = async (name: string) => {
    if (!favoriteModal) return;
    const displayName = name.trim() || (favoriteModal.url.length > 40 ? favoriteModal.url.slice(0, 40) + '...' : favoriteModal.url);
    await addFavorite(
      displayName,
      favoriteModal.protocol,
      favoriteModal.method,
      favoriteModal.url,
      // 旧数据的请求头可能为空，而收藏命令要求字符串；空字符串读取后同样表示没有请求头。
      favoriteModal.headers ?? '',
      favoriteModal.params,
      favoriteModal.body
    );
    setFavoriteModal(null);
    void refreshFavorites();
    onRefresh?.();
    await message('收藏成功！', { title: 'Connect Studio', kind: 'info' });
  };

  const filtered = protocol ? items.filter((i) => i.protocol === protocol) : items;

  return (
    <div className={sidePanelClass}>
      <div className={sidePanelHeaderClass}>
        <h3>历史记录</h3>
        <Button variant="outline" size="compact-sm" onClick={handleClear}>清空</Button>
      </div>
      {loading ? (
        <p className={mutedTextClass}>加载中...</p>
      ) : loadFailed ? (
        <p role="alert" className="text-xs text-destructive">历史记录加载失败</p>
      ) : filtered.length === 0 ? (
        <p className={mutedTextClass}>暂无历史</p>
      ) : (
        <ul className="list-none">
          {filtered.map((item) => (
            <li
              key={item.id}
              className={requestItemClass}
              aria-current={currentHistoryId === item.id ? 'true' : undefined}
              onClick={() => handleClick(item)}
            >
              <div className="flex flex-wrap items-center gap-1.5">
                <RequestTags protocol={item.protocol} method={item.method} />
                <button
                  type="button"
                  className={`${rowActionClass} ml-auto`}
                  title="收藏"
                  onClick={(e) => handleFavoriteClick(e, item)}
                  aria-label="收藏此记录"
                >
                  <Star />
                </button>
                <button
                  type="button"
                  className={rowDangerActionClass}
                  title="删除"
                  onClick={(e) => handleDelete(e, item.id)}
                  aria-label="删除此记录"
                >
                  <X />
                </button>
              </div>
              <span className={`${mutedTextClass} break-all`} title={item.url}>{item.url}</span>
              <span className="text-[11px] text-muted-foreground">
                {new Date(item.created_at).toLocaleString()}
              </span>
            </li>
          ))}
        </ul>
      )}
      <PromptDialog
        key={favoriteModal?.id}
        open={!!favoriteModal}
        title="收藏请求"
        defaultValue={
          favoriteModal
            ? favoriteModal.remark?.trim() ||
              (favoriteModal.url.length > 40 ? favoriteModal.url.slice(0, 40) + '...' : favoriteModal.url)
            : ''
        }
        placeholder="请输入收藏名称"
        onClose={() => setFavoriteModal(null)}
        onConfirm={handleFavoriteConfirm}
        confirmLabel="收藏"
      />
    </div>
  );
}
