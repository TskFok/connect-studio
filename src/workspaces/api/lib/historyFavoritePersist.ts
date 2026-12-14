import { useRequestStore } from '../stores/requestStore';
import { useResponseStore } from '../stores/responseStore';
import { addHistory, updateHistory, getHistoryById, getFavoriteById, updateFavorite } from './db';
import { resolveHistoryRemarkForUpdate, resolveFavoriteNameForUpdate } from './persistProjectEndpoint';

export async function resolveRemarkForHistoryPersistence(
  currentHistoryId: number | null,
  endpointRemark: string
): Promise<string | null> {
  if (currentHistoryId != null) {
    const row = await getHistoryById(currentHistoryId);
    return resolveHistoryRemarkForUpdate(row?.remark ?? null, endpointRemark);
  }
  return endpointRemark.trim() || null;
}

export async function persistFavoriteDraftIfNeeded(
  currentFavoriteId: number | null,
  args: {
    url: string;
    protocol: string;
    method: string | null;
    headers: string;
    params: string | null;
    body: string | null;
    endpointRemark: string;
  },
  refreshFavorites: () => void
): Promise<void> {
  if (currentFavoriteId == null) return;
  const fav = await getFavoriteById(currentFavoriteId);
  const name = resolveFavoriteNameForUpdate(fav?.name, args.url, args.endpointRemark);
  await updateFavorite(
    currentFavoriteId,
    name,
    args.protocol,
    args.method,
    args.url,
    args.headers,
    args.params,
    args.body
  );
  refreshFavorites();
}

/** 流断开时可能已切换请求，保存目标及表单必须来自连接发起时的同一份快照。 */
export function captureStreamHistory(protocol: 'ws' | 'sse') {
  const request = useRequestStore.getState();
  const { url, currentHistoryId, currentFavoriteId, endpointRemark } = request;
  const headers = request.getHeadersForStorage();
  const params = request.getParamsForStorage();
  return async (elapsed: number, status?: number) => {
    const { refreshHistory, refreshFavorites } = useResponseStore.getState();
    const remark = await resolveRemarkForHistoryPersistence(currentHistoryId, endpointRemark);
    const args = [protocol, null, url, headers, params, null, status, elapsed, undefined, undefined, remark] as const;
    if (currentHistoryId != null) {
      await updateHistory(currentHistoryId, ...args);
    } else {
      await persistFavoriteDraftIfNeeded(currentFavoriteId, {
        protocol, method: null, url, headers, params, body: null, endpointRemark,
      }, refreshFavorites);
      await addHistory(...args);
    }
    refreshHistory();
  };
}
