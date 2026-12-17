/** 与后端 sql-import-progress / sql-export-progress 事件 payload 一致 */
export type SqlIoProgressPayload = {
  current: number;
  total: number;
  bytes_read?: number;
  bytes_total?: number;
};

export function sqlIoProgressPercent(
  p: SqlIoProgressPayload | null
): number | undefined {
  if (!p) return undefined;
  if (p.total > 0) {
    return Math.min(100, Math.round((p.current / p.total) * 100));
  }
  if (
    p.bytes_total !== undefined &&
    p.bytes_total > 0 &&
    p.bytes_read !== undefined
  ) {
    return Math.min(100, Math.round((p.bytes_read / p.bytes_total) * 100));
  }
  return undefined;
}

export function formatSqlIoBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}
