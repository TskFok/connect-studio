/** 一行统计数字：上方为名称，下方为数值。 */
export function SummaryStats({
  label,
  items,
}: {
  label: string;
  items: { title: string; value: number }[];
}) {
  return (
    <dl aria-label={label} className="m-0 flex min-w-0 flex-wrap gap-x-8 gap-y-2">
      {items.map(({ title, value }) => (
        <div key={title} className="min-w-20">
          <dt className="whitespace-nowrap text-xs text-muted-foreground">
            {title}
          </dt>
          <dd className="m-0 text-xl font-semibold tabular-nums">
            {value.toLocaleString("zh-CN")}
          </dd>
        </div>
      ))}
    </dl>
  );
}
