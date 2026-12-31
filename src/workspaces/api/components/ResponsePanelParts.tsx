import { ChevronsDown, ChevronsUp } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { formatErrorTime } from '../lib/errorLogText';
import { useErrorLogStore } from '../stores/errorLogStore';
import { useSettingsStore } from '../stores/settingsStore';

/** HTTP 响应与流式响应共用的部分。 */

/** 展开或收起响应区。左右布局下没有展开操作，此时不显示。 */
export function ExpandResponseButton({ expanded, onToggle }: { expanded: boolean; onToggle?: () => void }) {
  if (!onToggle) return null;
  return (
    <Button
      variant="outline"
      size="compact-icon"
      className="aria-pressed:bg-accent aria-pressed:text-primary"
      title={expanded ? '收起响应区，恢复请求区高度' : '展开响应区至右侧可用高度'}
      onClick={onToggle}
      aria-label={expanded ? '收起响应区' : '展开响应区'}
      aria-pressed={expanded}
    >
      {expanded ? <ChevronsDown /> : <ChevronsUp />}
    </Button>
  );
}

export function EmptyNotice({ children }: { children: string }) {
  return <p className="px-5 py-10 text-center text-[13px] text-muted-foreground">{children}</p>;
}

const logBlockClass =
  'mt-2 whitespace-pre-wrap break-words rounded-sm border border-border bg-surface-subtle p-2.5 font-mono text-xs';

export function ErrorLogList() {
  const entries = useErrorLogStore((s) => s.entries);
  const collecting = useSettingsStore((s) => s.collectErrorLogs);
  if (!collecting) return <EmptyNotice>报错收集已关闭，请先在顶部开启“报错收集”开关。</EmptyNotice>;
  if (entries.length === 0) return <EmptyNotice>暂无错误日志</EmptyNotice>;
  return (
    <div className="divide-x-0 divide-y divide-solid divide-border">
      {entries.map((log) => (
        <article key={log.id} className="px-3.5 py-3">
          <header className="mb-1.5 flex items-center gap-2 text-xs text-muted-foreground">
            <span>{formatErrorTime(log.timestamp)}</span>
            <Badge variant="outline" className="bg-surface-muted text-muted-foreground">{log.source.toUpperCase()}</Badge>
          </header>
          <p className="break-words text-[13px] leading-normal">
            {log.name ? `${log.name}: ` : ''}
            {log.message}
          </p>
          {log.detail && <pre className={logBlockClass}>{log.detail}</pre>}
          {log.stack && <pre className={logBlockClass}>{log.stack}</pre>}
          {log.context && Object.keys(log.context).length > 0 && (
            <pre className={logBlockClass}>{JSON.stringify(log.context, null, 2)}</pre>
          )}
        </article>
      ))}
    </div>
  );
}
