import { Badge } from '@/components/ui/badge';
import { cn } from '@/lib/utils';

// 文字混入正文颜色，保证浅色主题下小字号的对比度。
const methodClasses: Partial<Record<string, string>> = {
  GET: 'border-success-border bg-success-soft text-[color-mix(in_srgb,var(--ok)_72%,var(--text-1))]',
  POST: 'border-[var(--accent-border)] bg-accent text-[color-mix(in_srgb,var(--accent)_72%,var(--text-1))]',
  PUT: 'border-warning-border bg-warning-soft text-[color-mix(in_srgb,var(--warn)_72%,var(--text-1))]',
  PATCH: 'border-warning-border bg-warning-soft text-[color-mix(in_srgb,var(--warn)_72%,var(--text-1))]',
  DELETE: 'border-destructive-border bg-destructive-soft text-[color-mix(in_srgb,var(--danger)_72%,var(--text-1))]',
  HEAD: 'border-info-border bg-info-soft text-[color-mix(in_srgb,var(--info)_72%,var(--text-1))]',
  OPTIONS: 'border-info-border bg-info-soft text-[color-mix(in_srgb,var(--info)_72%,var(--text-1))]',
};

const tagClass = 'px-1.5 text-[11px] font-medium leading-4';

/** 请求条目上的协议与方法标签。 */
export function RequestTags({ protocol, method }: { protocol: string; method?: string | null }) {
  return (
    <>
      <Badge variant="outline" className={cn(tagClass, 'bg-surface-muted uppercase text-muted-foreground')}>
        {protocol}
      </Badge>
      {method && (
        <Badge variant="outline" className={cn(tagClass, methodClasses[method.toUpperCase()] ?? 'text-muted-foreground')}>
          {method}
        </Badge>
      )}
    </>
  );
}
