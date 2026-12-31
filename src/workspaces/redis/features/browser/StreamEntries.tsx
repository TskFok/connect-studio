import { displayKey } from "../../lib/redisBytes";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { useEffect, useRef, useState } from "react";
import { useConfirmDialog } from "../../components/useConfirmDialog";
import { useTransientFeedback } from "../../components/useTransientFeedback";
import { addStreamEntry, deleteStreamEntries, getStreamEntries } from "./streamEntriesApi";
import type { StreamEntriesPage, StreamEntryField } from "./streamEntriesApi";
import { browserErrorMessage } from "./browserState";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { cardClass, emptyTextClass, noteClass, sectionHeadingClass, tableClass } from "../../components/classNames";

interface StreamEntriesProps {
  connectionId: string;
  streamKey: string;
  disabled?: boolean;
  onChanged?: () => void;
  onBusyChange?: (busy: boolean) => void;
}

const U64_MAX = 18446744073709551615n;
function parseId(value: string): [bigint, bigint] | null {
  if (!/^\d+-\d+$/.test(value) || value.length > 41) return null;
  const [ms, sequence] = value.split("-").map(BigInt);
  return ms <= U64_MAX && sequence <= U64_MAX ? [ms, sequence] : null;
}
function validRange(start: string, end: string): boolean {
  const first = start === "-" ? [0n, 0n] : parseId(start);
  const last = end === "+" ? [U64_MAX, U64_MAX] : parseId(end);
  return !!first && !!last && (first[0] < last[0] || (first[0] === last[0] && first[1] <= last[1]));
}
function parseFields(raw: string): StreamEntryField[] | null {
  try {
    const fields: unknown = JSON.parse(raw);
    if (!Array.isArray(fields) || fields.length === 0 || fields.length > 500) return null;
    if (!fields.every((pair) => Array.isArray(pair) && pair.length === 2 && pair.every((value) => typeof value === "string"))) return null;
    const result = fields.map(([field, value]: string[]) => ({ field, value }));
    if (result.reduce((bytes, pair) => bytes + new TextEncoder().encode(pair.field + pair.value).length, 0) > 4 * 1024 * 1024) return null;
    return result;
  } catch { return null; }
}

// A fresh instance per connection/key also invalidates an A → B → A round trip.
export function StreamEntries(props: StreamEntriesProps) {
  return <StreamEntriesScope key={JSON.stringify([props.connectionId, props.streamKey])} {...props} />;
}

function StreamEntriesScope({ connectionId, streamKey, disabled = false, onChanged, onBusyChange }: StreamEntriesProps) {
  const [query, setQuery] = useState({ start: "-", end: "+", reverse: false, count: 100, cursors: [null] as (string | null)[] });
  const [start, setStart] = useState("-");
  const [end, setEnd] = useState("+");
  const [page, setPage] = useState<StreamEntriesPage | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [entryId, setEntryId] = useState("*");
  const [fieldsJson, setFieldsJson] = useState('[["field","value"]]');
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const [notice, setNotice, noticeToken] = useTransientFeedback();
  const [refresh, setRefresh] = useState(0);
  const { confirm, confirmationDialog } = useConfirmDialog(
    JSON.stringify([connectionId, streamKey, disabled, loading, query, refresh, selected, entryId, fieldsJson]),
  );
  const generation = useRef(0);
  const mutation = useRef(false);
  const busyCallback = useRef(onBusyChange);
  busyCallback.current = onBusyChange;
  useEffect(() => { busyCallback.current?.(busy || loading); }, [busy, loading]);
  useEffect(() => () => { generation.current += 1; busyCallback.current?.(false); }, []);

  useEffect(() => {
    let current = true;
    setLoading(true); setError(null); setPage(null); setSelected([]);
    void getStreamEntries({ connection_id: connectionId, key: streamKey, start: query.start, end: query.end,
      cursor: query.cursors[query.cursors.length - 1], count: query.count, reverse: query.reverse })
      .then((result) => { if (current) setPage(result); })
      .catch((reason: unknown) => { if (current) setError(browserErrorMessage(reason, "Stream 消息操作失败，请重试。")); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [connectionId, streamKey, query, refresh, setError]);

  const unavailable = disabled || busy || loading;
  function applyRange() {
    if (!validRange(start, end)) { setError("消息范围无效：请输入完整 ID，并确保起点不大于终点。"); return; }
    setNotice(null); setQuery((previous) => ({ ...previous, start, end, cursors: [null] }));
  }
  async function mutate(kind: "add" | "delete") {
    if (unavailable || mutation.current) return;
    const fields = kind === "add" ? parseFields(fieldsJson) : null;
    if (kind === "add" && (!fields || (entryId !== "*" && (!parseId(entryId) || parseId(entryId)?.every((part) => part === 0n))))) {
      setError("消息 ID 或字段无效：ID 使用 * 或完整的非零 ID；字段为 1–500 组字符串键值对 JSON，总大小不超过 4 MiB。"); return;
    }
    if (kind === "delete" && selected.length === 0) return;
    const token = generation.current;
    const accepted = await confirm(
      kind === "add" ? `确认向 Stream「${displayKey(streamKey)}」添加消息？` : `确认删除 Stream「${displayKey(streamKey)}」选中的 ${selected.length} 条消息？此操作不可撤销，已有 Pending 引用不会被自动确认。`,
      kind === "add" ? { title: "确认添加消息", confirmLabel: "确认添加", danger: false } : undefined,
    );
    if (!accepted || token !== generation.current || mutation.current) return;
    mutation.current = true; setBusy(true); setError(null); setNotice(null);
    try {
      const result = kind === "add"
        ? await addStreamEntry({ connection_id: connectionId, key: streamKey, id: entryId, fields: fields! })
        : await deleteStreamEntries({ connection_id: connectionId, key: streamKey, ids: selected });
      if (token !== generation.current) return;
      setNotice(kind === "add" ? `已添加消息 ${result}` : `已删除 ${result} 条消息`);
      setSelected([]);
      // An append may be outside the current range/page; preserve the user's view.
      setRefresh((value) => value + 1);
      onChanged?.();
    } catch (reason) {
      if (token === generation.current) setError(browserErrorMessage(reason, "Stream 消息操作失败，请重试。"));
    } finally {
      if (token === generation.current) { mutation.current = false; setBusy(false); }
    }
  }

  return <section className="grid min-w-0 gap-4" aria-label="Stream 消息" aria-busy={busy || loading}>
    {confirmationDialog}
    <div className={sectionHeadingClass}>
      <div>
        <h3>Stream 消息</h3>
        <p className={noteClass}>按消息 ID 浏览、添加与删除，保留现有 TTL 和消费组。</p>
      </div>
      <Button variant="outline" size="compact" disabled={unavailable} onClick={() => { setNotice(null); setRefresh((value) => value + 1); }}>刷新消息</Button>
    </div>

    <div className="grid grid-cols-[minmax(0,1fr)_minmax(210px,0.55fr)] items-end gap-4">
      <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-end gap-3">
        <FormField label="起点 ID">{(control) => <Input {...control} size="compact" aria-label="消息范围起点" value={start} disabled={unavailable} onChange={(event) => setStart(event.target.value)} />}</FormField>
        <FormField label="终点 ID">{(control) => <Input {...control} size="compact" aria-label="消息范围终点" value={end} disabled={unavailable} onChange={(event) => setEnd(event.target.value)} />}</FormField>
        <Button variant="outline" size="compact" disabled={unavailable} onClick={applyRange}>应用消息范围</Button>
      </div>
      <div className="grid grid-cols-2 items-start gap-3">
        <FormField label="排序">{(control) => <OptionSelect {...control} aria-label="消息排序" value={query.reverse ? "desc" : "asc"} disabled={unavailable} onChange={(value) => setQuery({ ...query, reverse: value === "desc", cursors: [null] })} options={[{ value: "asc", label: "ID 升序" }, { value: "desc", label: "ID 降序" }]} />}</FormField>
        <FormField label="每页条数">{(control) => <OptionSelect {...control} aria-label="每页消息数" value={String(query.count)} disabled={unavailable} onChange={(value) => setQuery({ ...query, count: Number(value), cursors: [null] })} options={["50", "100", "250", "500"].map((count) => ({ value: count, label: count }))} />}</FormField>
      </div>
    </div>
    {error ? <Toast kind="error" message={error} onClose={() => setError(null)} resetKey={errorToken} /> : null}
    {notice ? <Toast kind="success" message={notice} onClose={() => setNotice(null)} resetKey={noticeToken} /> : null}

    <div className="min-w-0 overflow-hidden rounded-md border border-border">
      <div className="min-w-0 max-w-full overflow-x-auto">
        <table className={cn(tableClass, "table-fixed [&_td]:whitespace-normal [&_td]:align-middle [&_td]:[overflow-wrap:anywhere]")} aria-label="Stream 消息列表">
          <thead><tr><th className="w-10" aria-label="选择" /><th className="w-[28%]">消息 ID</th><th>字段与值</th></tr></thead>
          <tbody>
            {page?.entries.map((entry) => <tr key={entry.id} className={cn(selected.includes(entry.id) && "bg-accent")}>
              <td><Checkbox aria-label={`选择消息 ${entry.id}`} disabled={unavailable} checked={selected.includes(entry.id)} onChange={() => setSelected((previous) => previous.includes(entry.id) ? previous.filter((id) => id !== entry.id) : [...previous, entry.id])} /></td>
              <td><code>{entry.id}</code></td>
              <td><dl className="m-0 grid gap-1.5 font-mono text-xs [&>div]:grid [&>div]:grid-cols-[minmax(64px,0.65fr)_minmax(0,1.6fr)] [&>div]:gap-3 [&_:is(dt,dd)]:m-0 [&_:is(dt,dd)]:min-w-0 [&_:is(dt,dd)]:whitespace-pre-wrap [&_:is(dt,dd)]:[overflow-wrap:anywhere] [&_dt]:text-muted-foreground">{entry.fields.map(({ field, value }, index) => <div key={index}><dt>{field || <span className={noteClass}>空字段</span>}</dt><dd>{value || <span className={noteClass}>空字符串</span>}</dd></div>)}</dl></td>
            </tr>)}
            {loading || !page?.entries.length ? <tr><td colSpan={3}><p className={cn(emptyTextClass, "px-3 py-6 text-center")}>{loading ? "正在加载消息…" : error ? "消息未能加载，请刷新重试。" : "当前范围没有消息。"}</p></td></tr> : null}
          </tbody>
        </table>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-5 gap-y-3 border-t border-border bg-surface-subtle p-3 [&>div:last-child]:ml-auto">
        <div className="flex flex-wrap items-center gap-2.5">
          <span className="m-0 text-xs leading-normal text-muted-foreground">已选 {selected.length} 条</span>
          <Button variant="destructive-outline" size="compact" disabled={unavailable || selected.length === 0} onClick={() => void mutate("delete")}>删除选中消息</Button>
        </div>
        <div className="flex flex-wrap items-center gap-3 text-xs tabular-nums text-muted-foreground">
          <span>第 {query.cursors.length} 页 · 本页 {page?.entries.length ?? 0} 条</span>
          <div className="flex flex-wrap items-center gap-2.5">
            <Button variant="outline" size="compact" aria-label="上一页消息" disabled={unavailable || query.cursors.length === 1} onClick={() => setQuery({ ...query, cursors: query.cursors.slice(0, -1) })}>上一页</Button>
            <Button variant="outline" size="compact" aria-label="下一页消息" disabled={unavailable || !page?.has_more || !page.next_cursor} onClick={() => { if (page?.next_cursor) setQuery({ ...query, cursors: [...query.cursors, page.next_cursor] }); }}>下一页</Button>
          </div>
        </div>
      </div>
    </div>

    <section className={cn(cardClass, "content-start gap-4 p-4")} aria-label="新增 Stream 消息">
      <div className={sectionHeadingClass}>
        <div><h4>新增消息</h4><p className={noteClass}>使用 * 自动生成 ID，字段按字符串键值对填写。</p></div>
      </div>
      <div className="grid grid-cols-[minmax(160px,0.65fr)_minmax(0,1.6fr)] items-start gap-4">
        <FormField label="新增消息 ID" hint={<>自动 ID：* 或完整的 毫秒-序号</>}>{(control) => <Input {...control} size="compact" aria-label="新增消息 ID" value={entryId} disabled={unavailable} onChange={(event) => setEntryId(event.target.value)} />}</FormField>
        <FormField label={<>字段 JSON：[["字段", "值"]]</>}>{(control) => <Textarea {...control} size="compact" className="min-h-24 font-mono" aria-label="消息字段 JSON" rows={4} value={fieldsJson} disabled={unavailable} onChange={(event) => setFieldsJson(event.target.value)} />}</FormField>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2.5"><span className={noteClass}>最多 500 组字段，总大小不超过 4 MiB。</span><Button size="compact" disabled={unavailable} onClick={() => void mutate("add")}>添加消息</Button></div>
    </section>
    <p className={noteClass}>分页结果会随数据变化；新增消息可能位于当前范围或分页之外。</p>
  </section>;
}

export default StreamEntries;
