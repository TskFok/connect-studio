import { useEffect, useState } from 'react';
import { message, confirm } from '@tauri-apps/plugin-dialog';
import { useRequestStore } from '../../stores/requestStore';
import { useResponseStore } from '../../stores/responseStore';
import { getHistory, clearHistory, deleteHistoryById, addFavorite } from '../../lib/db';
import { Modal } from '../Modal';
import { FastTooltip } from '../FastTooltip/FastTooltip';
import type { HistoryItem } from '../../types';
import type { Protocol } from '../../types';

interface HistoryPanelProps {
  protocol: Protocol;
  onRefresh?: () => void;
}

export function HistoryPanel({ protocol, onRefresh }: HistoryPanelProps) {
  const [items, setItems] = useState<HistoryItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadFailed, setLoadFailed] = useState(false);
  const [favoriteModal, setFavoriteModal] = useState<HistoryItem | null>(null);
  const loadFrom = useRequestStore((s) => s.loadFrom);
  const currentHistoryId = useRequestStore((s) => s.currentHistoryId);
  const setHttpResponse = useResponseStore((s) => s.setHttpResponse);
  const historyRefreshTrigger = useResponseStore((s) => s.historyRefreshTrigger);
  const refreshFavorites = useResponseStore((s) => s.refreshFavorites);

  useEffect(() => {
    let active = true;
    void getHistory(protocol).then((list) => {
      if (!active) return;
      setItems(list);
      setLoadFailed(false);
      setLoading(false);
    }, () => {
      if (!active) return;
      setLoadFailed(true);
      setLoading(false);
    });
    return () => { active = false; };
  }, [protocol, historyRefreshTrigger]);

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
    setItems([]);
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
    setItems((prev) => prev.filter((i) => i.id !== id));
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
    refreshFavorites();
    onRefresh?.();
    await message('收藏成功！', { title: 'Connect Studio', kind: 'info' });
  };

  const filtered = protocol ? items.filter((i) => i.protocol === protocol) : items;

  const methodClass = (m?: string) => {
    if (!m) return '';
    const lower = m.toUpperCase();
    if (lower === 'GET') return 'method-get';
    if (lower === 'POST') return 'method-post';
    if (lower === 'PUT') return 'method-put';
    if (lower === 'PATCH') return 'method-patch';
    if (lower === 'DELETE') return 'method-delete';
    if (lower === 'HEAD') return 'method-head';
    if (lower === 'OPTIONS') return 'method-options';
    return '';
  };

  return (
    <div className="history-panel">
      <div className="panel-header">
        <h3>历史记录</h3>
        <button type="button" className="clear-btn" onClick={handleClear}>
          清空
        </button>
      </div>
      {loading ? (
        <p className="muted">加载中...</p>
      ) : loadFailed ? (
        <p role="alert">历史记录加载失败</p>
      ) : filtered.length === 0 ? (
        <p className="muted">暂无历史</p>
      ) : (
        <ul className="history-list">
          {filtered.map((item) => (
            <li
              key={item.id}
              className="history-item"
              aria-current={currentHistoryId === item.id ? 'true' : undefined}
              onClick={() => handleClick(item)}
            >
              <div className="history-item-main">
                <div className="history-item-tags">
                  <span className="item-protocol">{item.protocol}</span>
                  {item.method && (
                    <span className={`item-method ${methodClass(item.method)}`}>
                      {item.method}
                    </span>
                  )}
                  <FastTooltip label="收藏">
                    <button
                      type="button"
                      className="item-favorite-btn"
                      onClick={(e) => handleFavoriteClick(e, item)}
                      aria-label="收藏此记录"
                    >
                      ☆
                    </button>
                  </FastTooltip>
                  <FastTooltip label="删除">
                    <button
                      type="button"
                      className="item-delete-btn"
                      onClick={(e) => handleDelete(e, item.id)}
                      aria-label="删除此记录"
                    >
                      ×
                    </button>
                  </FastTooltip>
                </div>
                <FastTooltip label={item.url}>
                  <span className="item-url">{item.url}</span>
                </FastTooltip>
                <span className="item-time">
                  {new Date(item.created_at).toLocaleString()}
                </span>
              </div>
            </li>
          ))}
        </ul>
      )}
      <Modal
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
