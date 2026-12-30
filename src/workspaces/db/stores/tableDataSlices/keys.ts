// 按“连接 → 数据库 → 表”分层的缓存键，以及按键或前缀移除缓存项。

/** 表标识；table 传空串时得到整个数据库的前缀。 */
export function tableKey(
  connId: string,
  database: string,
  table: string
): string {
  return `${connId}|${database}|${table}`;
}

/** count 的缓存 key：仅表+whereClause 决定总数，换页/排序不变化 */
export function countCacheKey(key: string, whereClause: string): string {
  return `${key}|${whereClause}`;
}

export function omitKey<T>(
  record: Record<string, T>,
  key: string
): Record<string, T> {
  const next = { ...record };
  delete next[key];
  return next;
}

export function omitPrefix<T>(
  record: Record<string, T>,
  prefix: string
): Record<string, T> {
  return Object.fromEntries(
    Object.entries(record).filter(([key]) => !key.startsWith(prefix))
  );
}
