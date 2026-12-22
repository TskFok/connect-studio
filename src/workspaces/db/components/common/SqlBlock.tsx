import { cn } from "@/lib/utils";

/** 只读 SQL 文本块：保留换行，超长内容自动折行。 */
export function SqlBlock({
  sql,
  className,
}: {
  sql: string;
  className?: string;
}) {
  return (
    <pre
      className={cn(
        "m-0 whitespace-pre-wrap rounded-md bg-muted p-3 font-mono text-xs leading-relaxed text-foreground [overflow-wrap:anywhere]",
        className
      )}
    >
      <code className="font-[inherit]">{sql}</code>
    </pre>
  );
}
