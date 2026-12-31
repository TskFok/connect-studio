import { X } from 'lucide-react';
import { confirm } from '@tauri-apps/plugin-dialog';
import { useRequestStore } from '../../stores/requestStore';
import { deleteFavorite } from '../../lib/db';
import { refreshFavorites, useFavoritesQuery } from '../../lib/queries';
import type { FavoriteItem } from '../../types';
import type { Protocol } from '../../types';
import { mutedTextClass, requestItemClass, rowDangerActionClass, sidePanelClass, sidePanelHeaderClass } from '../classNames';
import { RequestTags } from '../RequestTags';

interface FavoritesPanelProps {
  protocol: Protocol;
  onRefresh?: () => void;
}

export function FavoritesPanel({
  protocol,
  onRefresh,
}: FavoritesPanelProps) {
  const { data: items = [], isPending: loading } = useFavoritesQuery();
  const loadFrom = useRequestStore((s) => s.loadFrom);
  const currentFavoriteId = useRequestStore((s) => s.currentFavoriteId);

  const handleClick = (item: FavoriteItem) => {
    void (async () => {
      await loadFrom({
        source: { kind: 'favorite', id: item.id },
        protocol: item.protocol,
        method: item.method ?? undefined,
        url: item.url,
        headers: item.headers ?? undefined,
        params: item.params ?? undefined,
        body: item.body ?? undefined,
        endpointRemark: item.name,
      });
      onRefresh?.();
    })();
  };

  const handleDelete = async (e: React.MouseEvent, id: number) => {
    e.stopPropagation();
    const ok = await confirm('确定要删除这条收藏吗？', {
      title: '确认删除',
      kind: 'warning',
      okLabel: '确定',
      cancelLabel: '取消',
    });
    if (!ok) return;
    await deleteFavorite(id);
    void refreshFavorites();
    onRefresh?.();
  };

  const filtered = protocol ? items.filter((i) => i.protocol === protocol) : items;

  return (
    <div className={sidePanelClass}>
      <div className={sidePanelHeaderClass}>
        <h3>收藏</h3>
      </div>
      {loading ? (
        <p className={mutedTextClass}>加载中...</p>
      ) : filtered.length === 0 ? (
        <p className={mutedTextClass}>暂无收藏</p>
      ) : (
        <ul className="list-none">
          {filtered.map((item) => (
            <li
              key={item.id}
              className={requestItemClass}
              aria-current={currentFavoriteId === item.id ? 'true' : undefined}
              onClick={() => handleClick(item)}
            >
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="mr-1 break-words text-[13px] font-semibold">{item.name}</span>
                <RequestTags protocol={item.protocol} method={item.method} />
                <button
                  type="button"
                  className={`${rowDangerActionClass} ml-auto`}
                  title="删除"
                  onClick={(e) => handleDelete(e, item.id)}
                  aria-label="删除此收藏"
                >
                  <X />
                </button>
              </div>
              <span className={`${mutedTextClass} break-all`} title={item.url}>{item.url}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
