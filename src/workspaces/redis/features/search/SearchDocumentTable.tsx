import { displayKey } from "../../lib/redisBytes";
import { useMemo, useState } from "react";
import type { JsonValue, SearchKeyResult } from "../../lib/types";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { dataTableClass, tableWrapClass } from "../../components/classNames";

function DocumentValue({ value }: { value: JsonValue }) {
  const [expanded, setExpanded] = useState(false);
  const text = typeof value === "string" ? value : JSON.stringify(value, null, 2);
  const truncated = text.length > 2000;
  return <div className="[&_pre]:m-0 [&_pre]:max-h-60 [&_pre]:min-w-[100px] [&_pre]:max-w-[380px] [&_pre]:overflow-auto [&_pre]:whitespace-pre-wrap [&_pre]:font-mono [&_pre]:text-xs [&_pre]:leading-normal [&_pre]:[overflow-wrap:anywhere]">
    <pre>{truncated && !expanded ? `${text.slice(0, 2000)}…` : text}</pre>
    {truncated ? <Button variant="ghost" size="compact" onClick={() => setExpanded((current) => !current)}>{expanded ? "收起字段" : "展开完整字段"}</Button> : null}
  </div>;
}

export function SearchDocumentTable({ documents }: { documents: SearchKeyResult[] }) {
  const columns = useMemo(() => {
    const names = new Set<string>();
    for (const document of documents) {
      for (const field of document.fields ?? []) {
        if (names.size < 24) names.add(field.name);
      }
    }
    return [...names];
  }, [documents]);
  const hasExtra = documents.some((document) => document.fields?.some((field) => !columns.includes(field.name)));
  return <div className={cn(tableWrapClass, "max-w-full overflow-auto [&_:is(th,td)]:min-w-[100px] [&_:is(th,td)]:max-w-[400px] [&_:is(th,td)]:align-top [&_dd]:mx-0 [&_dd]:mb-3.5 [&_dd]:mt-1.5 [&_details]:min-w-[200px] [&_summary]:cursor-pointer [&_summary]:text-primary")}>
    <table className={cn(dataTableClass, "min-w-[360px]")} aria-label="搜索文档结果">
      <thead><tr>
        <th scope="col">键名</th><th scope="col">类型</th>
        {columns.map((name) => <th scope="col" key={name}>{name || "（空字段）"}</th>)}
        {hasExtra ? <th scope="col">其他字段</th> : null}
        <th scope="col">文档状态</th>
      </tr></thead>
      <tbody>{documents.map((document) => {
        const fields = new Map(document.fields?.map((field) => [field.name, field.value]));
        const extras = document.fields?.filter((field) => !columns.includes(field.name)) ?? [];
        return <tr key={document.key}>
          <th scope="row"><code>{displayKey(document.key)}</code></th><td>{document.key_type}</td>
          {columns.map((name) => <td key={name}>{fields.has(name)
            ? <DocumentValue key={`${document.key}:${name}`} value={fields.get(name)!} />
            : <span aria-label="字段不存在">—</span>}</td>)}
          {hasExtra ? <td>{extras.length ? <details><summary>{extras.length} 个其他字段</summary><dl>
            {extras.map((field) => <div key={field.name}><dt>{field.name || "（空字段）"}</dt><dd><DocumentValue value={field.value} /></dd></div>)}
          </dl></details> : "—"}</td> : null}
          <td>{document.fields == null ? "文档已过期或内容不可用" : document.fields.length ? "已加载" : "无字段"}</td>
        </tr>;
      })}</tbody>
    </table>
  </div>;
}
