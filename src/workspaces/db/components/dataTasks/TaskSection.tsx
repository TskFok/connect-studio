import type { ReactNode } from "react";

/** 数据任务面板内的分组：标题行 + 内容。 */
export function TaskSection({
  title,
  extra,
  children,
}: {
  title: string;
  /** 标题行右侧的操作。 */
  extra?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section
      aria-label={title}
      className="min-w-0 rounded-md border border-solid border-border"
    >
      <div className="flex min-h-9 items-center justify-between gap-2 border-0 border-b border-solid border-border px-3 py-1">
        <span className="min-w-0 font-semibold [overflow-wrap:anywhere]">
          {title}
        </span>
        {extra}
      </div>
      <div className="flex flex-col gap-2 p-3">{children}</div>
    </section>
  );
}
