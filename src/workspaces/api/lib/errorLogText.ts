import type { ErrorLogEntry } from '../stores/errorLogStore';

export function formatErrorTime(timestamp: number): string {
  const d = new Date(timestamp);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(
    d.getHours()
  )}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function buildErrorLogCopyText(logs: ErrorLogEntry[]): string {
  if (logs.length === 0) return '';
  return logs
    .map((log) => {
      const lines = [
        `[${formatErrorTime(log.timestamp)}] [${log.source}] ${log.name ? `${log.name}: ` : ''}${log.message}`,
      ];
      if (log.detail) lines.push(`detail: ${log.detail}`);
      if (log.stack) lines.push(`stack:\n${log.stack}`);
      if (log.context && Object.keys(log.context).length > 0) {
        lines.push(`context:\n${JSON.stringify(log.context, null, 2)}`);
      }
      return lines.join('\n');
    })
    .join('\n\n');
}
