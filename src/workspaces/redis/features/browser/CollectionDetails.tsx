import { useEffect, useRef, useState } from "react";
import { hasErrorCode } from "../../lib/errorCode";
import { byteIdentity, byteLength, bytesFromInput, bytesToInput, bytesToSingleLineInput, bytesToMultilineInput, displayBytes, displayKey, isBinary, type ByteFormat, type RedisBytes } from "../../lib/redisBytes";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";
import { useConfirmDialog } from "../../components/useConfirmDialog";
import { getCollectionPage, getListEntry, mutateCollection, type CollectionEntry, type CollectionKind, type CollectionMutation, type CollectionOrder, type CollectionPage } from "./collectionApi";
import { browserErrorMessage } from "./browserState";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { actionTableClass, boxedTableWrapClass, cardClass, cardHeadingClass, emptyTextClass, helpClass, panelHeadingClass, statusNoticeClass, valueCodeClass } from "../../components/classNames";

export interface CollectionDetailsProps {
  connectionId: string;
  keyName: string;
  kind: CollectionKind;
  disabled?: boolean;
  onBusyChange?: (busy: boolean) => void;
  onChanged?: () => void;
}

export function CollectionDetails(props: CollectionDetailsProps) {
  return <CollectionDetailsSession key={JSON.stringify([props.connectionId, props.keyName, props.kind])} {...props} />;
}

function integerInRange(value: string, min: bigint, max: bigint): string | null {
  if (value.length > 20 || !/^-?\d+$/.test(value)) return null;
  const number = BigInt(value);
  return number >= min && number <= max ? number.toString() : null;
}

function fieldTtlLabel(ttl: number | null) {
  if (ttl === null || ttl === undefined) return "不可用";
  if (ttl === -1) return "不过期";
  if (ttl === -2) return "字段已过期";
  return `${ttl} ms`;
}

function CollectionDetailsSession({ connectionId, keyName, kind, disabled = false, onBusyChange, onChanged }: CollectionDetailsProps) {
  const [page, setPage] = useState<CollectionPage | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const [cursor, setCursor] = useState("0");
  const [history, setHistory] = useState<string[]>([]);
  const [pattern, setPattern] = useState("*");
  const [appliedPattern, setAppliedPattern] = useState<RedisBytes>("*");
  const [patternFormat, setPatternFormat] = useState<ByteFormat>("utf8");
  const [nameFormat, setNameFormat] = useState<ByteFormat>("utf8");
  const [valueFormat, setValueFormat] = useState<ByteFormat>("utf8");
  const [editing, setEditing] = useState<CollectionEntry | null>(null);
  const [entryName, setEntryName] = useState("");
  const [value, setValue] = useState("");
  const [score, setScore] = useState("0");
  const [prepend, setPrepend] = useState(false);
  const [order, setOrder] = useState<CollectionOrder>(kind === "zset" ? "score_asc" : "scan");
  const [ttlTarget, setTtlTarget] = useState<CollectionEntry | null>(null);
  const [fieldTtl, setFieldTtl] = useState("60000");
  const [listIndex, setListIndex] = useState("0");
  const [indexResult, setIndexResult] = useState<{ index: string; entry: CollectionEntry | null } | null>(null);
  const [trimCount, setTrimCount] = useState("1");
  const { confirm, confirmationDialog } = useConfirmDialog(JSON.stringify([
    connectionId, keyName, kind, disabled, busy, cursor, pattern, appliedPattern,
    editing?.id, entryName, value, nameFormat, valueFormat, patternFormat, score, prepend, order, ttlTarget?.id, fieldTtl, listIndex, trimCount,
  ]));
  const confirmationRef = useRef(confirm);
  confirmationRef.current = confirm;
  const request = useRef(0);
  const mounted = useRef(false);
  const inFlight = useRef(false);
  const callbacks = useRef({ onBusyChange, onChanged });
  callbacks.current = { onBusyChange, onChanged };
  const blocked = busy || disabled;
  const current = (token: number) => mounted.current && request.current === token;

  const pageInput = (next: string, match: RedisBytes, nextOrder = order) => ({
    connection_id: connectionId, key: keyName, kind, cursor: next, count: 100, pattern: match,
    ...(kind === "zset" ? { order: nextOrder } : {}),
  });

  const load = async (next: string, match: RedisBytes, previous: string[], nextOrder = order) => {
    if (inFlight.current) return;
    const token = ++request.current;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await getCollectionPage(pageInput(next, match, nextOrder));
      if (!current(token)) return;
      setPage(result);
      setCursor(next);
      setHistory(previous);
      setAppliedPattern(match);
      setOrder(nextOrder);
      setEditing(null);
      setTtlTarget(null);
      setIndexResult(null);
    } catch (caught) {
      if (current(token)) setError(browserErrorMessage(caught, "集合读取失败；单页超过 2,000 条、4 MiB 时会拒绝返回。可缩小匹配范围后重试。"));
    } finally {
      if (current(token)) { inFlight.current = false; setBusy(false); }
    }
  };

  useEffect(() => {
    mounted.current = true;
    inFlight.current = false;
    void load("0", "*", []);
    return () => { mounted.current = false; request.current += 1; callbacks.current.onBusyChange?.(false); };
    // Session is remounted whenever connection, key or kind changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => { callbacks.current.onBusyChange?.(busy); }, [busy]);

  const write = async (mutation: CollectionMutation, confirmation: string, options?: Parameters<typeof confirm>[1]) => {
    if (blocked || inFlight.current) return;
    const previousRequest = request.current;
    const deleting = mutation.operation === "hash_delete" || mutation.operation === "set_remove" || mutation.operation === "zset_remove" || mutation.operation === "list_trim";
    const accepted = await confirm(confirmation, options ?? (deleting ? undefined : {
      title: editing ? "确认保存修改" : "确认添加一项",
      confirmLabel: editing ? "确认保存" : "确认添加",
      danger: false,
    }));
    if (!accepted || confirmationRef.current !== confirm || !current(previousRequest) || inFlight.current) return;
    const token = ++request.current;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      await mutateCollection({ connection_id: connectionId, key: keyName, mutation });
      if (!current(token)) return;
      setEditing(null); setEntryName(""); setValue(""); setPage(null); setTtlTarget(null); setIndexResult(null);
      callbacks.current.onChanged?.();
      // A mutation can invalidate SCAN cursors or shift list indexes.
      const refreshed = await getCollectionPage(pageInput("0", appliedPattern)).catch((caught: unknown) => {
        if (hasErrorCode(caught, "KEY_NOT_FOUND")) {
          return { entries: [], next_cursor: "0", has_more: false, total: "0", ttl_ms: -2, hash_field_ttl_supported: page?.hash_field_ttl_supported ?? null } satisfies CollectionPage;
        }
        throw caught;
      });
      if (!current(token)) return;
      setPage(refreshed); setCursor("0"); setHistory([]);
    } catch (caught) {
      if (current(token)) {
        const ttlUnavailable = kind === "hash" && hasErrorCode(caught, "UNSUPPORTED_FEATURE");
        setError(ttlUnavailable ? "字段 TTL 操作不可用，请确认 Redis 版本至少为 7.4，且账号拥有 HPTTL、HPEXPIRE、HPERSIST 和 EVAL 所需权限。" : browserErrorMessage(caught, "操作或刷新失败，请刷新确认结果；不会自动重试写入。删除最后一项后键会消失。"));
      }
    } finally {
      if (current(token)) { inFlight.current = false; setBusy(false); }
    }
  };

  const save = () => {
    let mutation: CollectionMutation;
    try {
      const nameBytes = kind === "list" ? "" : editing?.id ?? bytesFromInput(entryName, nameFormat);
      const valueBytes = kind === "hash" || kind === "list" ? bytesFromInput(value, valueFormat) : "";
      if (byteLength(nameBytes) > 1024 * 1024 || byteLength(valueBytes) > 1024 * 1024) {
        throw new Error("单个字段或值不能超过 1 MiB。");
      }
      if (kind === "hash") mutation = { operation: "hash_set", field: nameBytes, value: valueBytes };
      else if (kind === "set") mutation = { operation: "set_add", member: nameBytes };
      else if (kind === "zset") {
        if (!score.trim() || !Number.isFinite(Number(score))) throw new Error("分数必须是有限数值。");
        mutation = { operation: "zset_add", member: nameBytes, score: Number(score) };
      } else {
        if (editing && typeof editing.id !== "string") throw new Error("List 索引格式无效。");
        mutation = editing ? { operation: "list_set", index: editing.id as string, value: valueBytes } : { operation: "list_append", value: valueBytes, prepend };
      }
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : "数据编码无效。");
      return;
    }
    void write(mutation, editing ? "确认保存此项修改？只更新这一项，其他数据保持不变。" : "确认添加这一项？Hash 同名字段或 ZSet 同名成员会被更新。");
  };

  const edit = (entry: CollectionEntry) => {
    const nextNameFormat = isBinary(entry.id) ? "hex" : "utf8";
    const nextValueFormat = isBinary(entry.value) ? "hex" : "utf8";
    setTtlTarget(null); setEditing(entry);
    setNameFormat(nextNameFormat); setValueFormat(nextValueFormat);
    setEntryName(bytesToInput(entry.id, nextNameFormat)); setValue(bytesToInput(entry.value, nextValueFormat));
    setScore(String(entry.score ?? 0));
  };
  const changeFormat = (text: string, format: ByteFormat, next: ByteFormat, setText: (value: string) => void, setFormat: (value: ByteFormat) => void, singleLine = false) => {
    try {
      setText((singleLine ? bytesToSingleLineInput : bytesToMultilineInput)(bytesFromInput(text, format), next)); setFormat(next); setError(null);
    } catch (caught) { setError(caught instanceof Error ? caught.message : "数据编码无效。"); }
  };
  const formatSelect = (label: string, format: ByteFormat, change: (format: ByteFormat) => void, locked = blocked) => <FormField label={label}>{(control) => <OptionSelect {...control} aria-label={label} value={format} disabled={locked} onChange={(value) => change(value as ByteFormat)} options={[{ value: "utf8", label: "UTF-8" }, { value: "hex", label: "Hex" }, { value: "base64", label: "Base64" }]} />}</FormField>;
  const search = () => {
    if (blocked) return;
    try {
      const match = bytesFromInput(pattern, patternFormat);
      if (byteLength(match) > 4096) throw new Error("匹配模式不能超过 4096 字节。");
      void load("0", match, []);
    } catch (caught) { setError(caught instanceof Error ? caught.message : "匹配模式编码无效。"); }
  };

  const remove = (entry: CollectionEntry) => {
    const mutation: CollectionMutation = kind === "hash" ? { operation: "hash_delete", field: entry.id } : kind === "set" ? { operation: "set_remove", member: entry.id } : { operation: "zset_remove", member: entry.id };
    void write(mutation, "确认删除所选项？其他数据保持不变，删除最后一项后键会消失。");
  };

  const updateFieldTtl = () => {
    if (!ttlTarget || !page?.hash_field_ttl_supported) return;
    const ttl = integerInRange(fieldTtl, 1n, 3153600000000n);
    if (ttl === null) { setError("TTL 必须是 1 到 3153600000000 之间的整数毫秒（最多 36500 天）。"); return; }
    void write({ operation: "hash_expire", field: ttlTarget.id, ttl_ms: ttl }, `确认将字段「${displayBytes(ttlTarget.id)}」的 TTL 设置为 ${ttl} 毫秒？到期后该字段会自动删除。`, {
      title: "确认设置字段 TTL", confirmLabel: "确认设置", danger: false,
    });
  };

  const trimList = (fromHead: boolean) => {
    const count = integerInRange(trimCount, 1n, 9223372036854775806n);
    if (count === null) { setError("删除数量必须是 1 到 9223372036854775806 之间的整数。"); return; }
    void write({ operation: "list_trim", count, from_head: fromHead }, `确认从 List「${displayKey(keyName)}」的${fromHead ? "头部" : "尾部"}删除 ${count} 项？数量超过长度时将清空整个 List，键也会删除。此操作不可撤销。`);
  };

  const lookupIndex = async () => {
    if (blocked || inFlight.current) return;
    const index = integerInRange(listIndex, -9223372036854775808n, 9223372036854775807n);
    if (index === null) { setError("索引必须是 -9223372036854775808 到 9223372036854775807 之间的整数。"); return; }
    const token = ++request.current;
    inFlight.current = true;
    setBusy(true); setError(null); setIndexResult(null); setEditing(null);
    try {
      const entry = await getListEntry({ connection_id: connectionId, key: keyName, index });
      if (current(token)) setIndexResult({ index, entry });
    } catch (caught) {
      if (current(token)) setError(browserErrorMessage(caught, "索引查询失败，请重试。"));
    } finally {
      if (current(token)) { inFlight.current = false; setBusy(false); }
    }
  };
  const typeName = { hash: "Hash", list: "List", set: "Set", zset: "Sorted Set" }[kind];

  return <section className="grid gap-3.5 min-w-0" aria-label={`${typeName} 分页详情`}>
    {confirmationDialog}
    <div className={cn(panelHeadingClass, "items-center flex-wrap")}><h3>{typeName}</h3><span className={helpClass}>总项数：{page?.total ?? "—"} · 当前页：{page?.entries.length ?? 0} 项</span></div>
    <p className={helpClass}>{kind === "list" ? "按索引分页。其他客户端修改 List 时索引可能移动，编辑前请刷新。" : kind === "zset" && order !== "scan" ? "按分数顺序每页浏览 100 项；同分成员按字典顺序排列，降序时一并反转。并发修改可能使分页位置移动，请刷新查看最新结果。" : "SCAN 每次请求 100 项；数量是提示，最多接受 2,000 项 / 4 MiB。空页也可能有下一页。并发修改时可能重复或遗漏，请刷新重新扫描。"}</p>
    {kind === "hash" && page?.hash_field_ttl_supported === false && <p className={helpClass}>当前连接无法使用字段 TTL（需要 Redis 7.4+ 及相应命令权限）。</p>}
    {kind === "zset" && <FormField label="浏览顺序">
      {(control) => (
        <OptionSelect {...control} aria-label="浏览顺序" value={order} disabled={blocked} onChange={(value) => {
          const nextOrder = value as CollectionOrder;
          if (!blocked) void load("0", "*", [], nextOrder);
        }} options={[
            { value: "score_asc", label: "分数升序" },
            { value: "score_desc", label: "分数降序" },
            { value: "scan", label: "成员匹配扫描" },
          ]}
        />
      )}
    </FormField>}
    {kind !== "list" && (kind !== "zset" || order === "scan") && <form className="grid items-end gap-2.5 grid-cols-[minmax(0,1fr)_auto]" onSubmit={(event) => { event.preventDefault(); search(); }}>
      <div className="grid min-w-0 gap-3">
      <FormField label={kind === "hash" ? "字段匹配模式" : "成员匹配模式"}>{(control) => <Input {...control} size="compact" aria-label={kind === "hash" ? "字段匹配模式" : "成员匹配模式"} value={pattern} maxLength={12288} disabled={blocked} onChange={(event) => setPattern(event.target.value)} />}</FormField>
      {formatSelect("匹配模式编码", patternFormat, (next) => changeFormat(pattern, patternFormat, next, setPattern, setPatternFormat, true))}
      </div>
      <Button size="compact" type="submit" disabled={blocked}>搜索</Button>
    </form>}
    {kind === "list" && <div className={cn(cardClass, "content-start [&>button]:justify-self-start")}>
      <form className="grid items-end gap-2.5 grid-cols-[minmax(0,1fr)_auto]" onSubmit={(event) => { event.preventDefault(); void lookupIndex(); }}>
        <FormField label="查询索引">{(control) => <Input {...control} size="compact" aria-label="查询索引" value={listIndex} maxLength={20} disabled={blocked} onChange={(event) => { setListIndex(event.target.value); setIndexResult(null); }} />}</FormField>
        <Button variant="outline" size="compact" type="submit" disabled={blocked}>查询索引</Button>
      </form>
      <p className={helpClass}>索引从 0 开始，-1 表示尾项，-2 表示倒数第二项。</p>
      {indexResult && <div className="grid min-w-0 gap-3" aria-label="索引查询结果">
        {indexResult.entry ? <>
          <span className={helpClass}>查询 {indexResult.index} · 绝对索引 {displayBytes(indexResult.entry.id)}</span>
          <code className={valueCodeClass}>{displayBytes(indexResult.entry.value)}</code>
          <div className="flex gap-1.5"><Button variant="ghost" size="compact" disabled={blocked} aria-label={`编辑查询结果 ${displayBytes(indexResult.entry.id)}`} onClick={() => indexResult.entry && edit(indexResult.entry)}>编辑查询结果</Button></div>
        </> : <p className={emptyTextClass}>该索引不存在：{indexResult.index}。</p>}
      </div>}
    </div>}
    {error && <Toast kind="error" message={error} onClose={() => setError(null)} resetKey={errorToken} />}
    {busy && <p role="status" className={statusNoticeClass}>正在处理集合数据…</p>}
    <div className={boxedTableWrapClass}><table className={cn(actionTableClass, "min-w-[520px]", kind === "hash" && "[&_:is(th,td):nth-child(3)]:w-px [&_:is(th,td):nth-child(3)]:whitespace-nowrap")}><thead><tr>
      {(kind === "hash" || kind === "list") && <th scope="col">{kind === "hash" ? "字段" : "索引"}</th>}
      <th scope="col">{kind === "set" || kind === "zset" ? "成员" : "值"}</th>{kind === "zset" && <th scope="col">分数</th>}{kind === "hash" && <th scope="col">字段 TTL</th>}<th scope="col">操作</th>
    </tr></thead><tbody>{page?.entries.map((entry, index) => <tr key={`${index}:${byteIdentity(entry.id)}`}>
      {(kind === "hash" || kind === "list") && <td><code className={valueCodeClass}>{displayBytes(entry.id)}</code></td>}
      <td><code className={valueCodeClass}>{displayBytes(entry.value)}</code></td>{kind === "zset" && <td><code>{entry.score}</code></td>}
      {kind === "hash" && <td><code>{fieldTtlLabel(entry.ttl_ms)}</code></td>}
      <td><div className="flex gap-1.5">{kind !== "set" && <Button variant="ghost" size="compact" disabled={blocked} aria-label={`编辑 ${displayBytes(entry.id)}`} onClick={() => edit(entry)}>编辑</Button>}
        {kind === "hash" && <Button variant="ghost" size="compact" disabled={blocked || !page?.hash_field_ttl_supported || entry.ttl_ms === -2} aria-label={`设置字段 TTL ${displayBytes(entry.id)}`} onClick={() => { setEditing(null); setTtlTarget(entry); setFieldTtl(entry.ttl_ms !== null && entry.ttl_ms > 0 ? String(entry.ttl_ms) : "60000"); }}>TTL</Button>}
        {kind !== "list" && <Button variant="destructive-outline" size="compact" disabled={blocked} aria-label={`删除 ${displayBytes(entry.id)}`} onClick={() => remove(entry)}>删除</Button>}</div></td>
    </tr>)}</tbody></table></div>
    {page && page.entries.length === 0 && <p className={emptyTextClass}>{page.ttl_ms === -2 ? "键已不存在。" : "本页没有匹配项。"}</p>}
    <div className="flex gap-1.5">
      <Button variant="outline" size="compact" disabled={blocked || cursor === "0"} onClick={() => void load("0", appliedPattern, [])}>首页</Button>
      <Button variant="outline" size="compact" disabled={blocked || history.length === 0} onClick={() => void load(history[history.length - 1], appliedPattern, history.slice(0, -1))}>上一页</Button>
      <Button variant="outline" size="compact" disabled={blocked || !page?.has_more} onClick={() => page && void load(page.next_cursor, appliedPattern, [...history, cursor].slice(-100))}>下一页</Button>
      <Button variant="outline" size="compact" disabled={blocked} onClick={() => void load("0", appliedPattern, [])}>刷新</Button>
    </div>
    {kind === "hash" && ttlTarget && <form className={cn(cardClass, "content-start [&>button]:justify-self-start")} onSubmit={(event) => { event.preventDefault(); updateFieldTtl(); }}>
      <div className={cardHeadingClass}><h4>字段 TTL · {displayBytes(ttlTarget.id)}</h4></div>
      <p className={helpClass}>当前字段 TTL：{fieldTtlLabel(ttlTarget.ttl_ms)}。字段到期后自动删除；整个键的过期时间仍然生效。</p>
      <FormField label="字段 TTL（毫秒）">{(control) => <Input {...control} size="compact" aria-label="字段 TTL（毫秒）" inputMode="numeric" maxLength={16} value={fieldTtl} disabled={blocked} onChange={(event) => setFieldTtl(event.target.value)} />}</FormField>
      <div className="flex gap-1.5">
        <Button size="compact" type="submit" disabled={blocked}>设置 TTL</Button>
        <Button variant="outline" size="compact" disabled={blocked || ttlTarget.ttl_ms === -1} onClick={() => void write({ operation: "hash_persist", field: ttlTarget.id }, `确认移除字段「${displayBytes(ttlTarget.id)}」的 TTL？字段将不再单独过期。`, { title: "确认移除字段 TTL", confirmLabel: "确认移除", danger: false })}>移除 TTL</Button>
        <Button variant="outline" size="compact" disabled={blocked} onClick={() => setTtlTarget(null)}>取消 TTL 编辑</Button>
      </div>
    </form>}
    {kind === "list" && <div className={cn(cardClass, "content-start [&>button]:justify-self-start")}>
      <div className={cardHeadingClass}><h4>头尾批量删除</h4></div>
      <FormField label="删除数量">{(control) => <Input {...control} size="compact" aria-label="删除数量" inputMode="numeric" maxLength={19} value={trimCount} disabled={blocked} onChange={(event) => setTrimCount(event.target.value)} />}</FormField>
      <div className="flex gap-1.5">
        <Button variant="destructive-outline" size="compact" disabled={blocked || !page || page.total === "0"} onClick={() => trimList(true)}>从头部删除</Button>
        <Button variant="destructive-outline" size="compact" disabled={blocked || !page || page.total === "0"} onClick={() => trimList(false)}>从尾部删除</Button>
      </div>
    </div>}
    <form className={cn(cardClass, "content-start [&>button]:justify-self-start")} onSubmit={(event) => { event.preventDefault(); save(); }}>
      <div className={cardHeadingClass}><h4>{editing ? `编辑 ${kind === "list" ? "索引" : "项"} ${displayBytes(editing.id)}` : "添加一项"}</h4></div>
      <div className={kind === "zset" ? "grid grid-cols-2 gap-2.5" : "grid min-w-0 gap-3"}>
        {kind !== "list" && <div className="grid min-w-0 gap-3">
        <FormField label={kind === "hash" ? "字段名" : "成员"}>{(control) => <Input {...control} size="compact" aria-label={kind === "hash" ? "字段名" : "成员"} value={entryName} disabled={blocked || editing !== null} onChange={(event) => setEntryName(event.target.value)} />}</FormField>
        {formatSelect(kind === "hash" ? "字段名编码" : "成员编码", nameFormat, (next) => changeFormat(entryName, nameFormat, next, setEntryName, setNameFormat, true), blocked || editing !== null)}
        </div>}
        {(kind === "hash" || kind === "list") && <FormField label="值">{(control) => <Textarea {...control} size="compact" aria-label="值" value={value} disabled={blocked} onChange={(event) => setValue(event.target.value)} />}</FormField>}
        {(kind === "hash" || kind === "list") && formatSelect("值编码", valueFormat, (next) => changeFormat(value, valueFormat, next, setValue, setValueFormat))}
        {kind === "zset" && <FormField label="分数">{(control) => <Input {...control} size="compact" aria-label="分数" value={score} disabled={blocked} onChange={(event) => setScore(event.target.value)} />}</FormField>}
      </div>
      {kind === "list" && !editing && <Checkbox checked={prepend} disabled={blocked} onChange={(event) => setPrepend(event.target.checked)} className="text-xs">添加到头部（默认尾部）</Checkbox>}
      <div className="flex gap-1.5">
        <Button size="compact" type="submit" disabled={blocked}>{editing ? "保存此项" : "添加"}</Button>
        {editing && <Button variant="outline" size="compact" disabled={blocked} onClick={() => { setEditing(null); setEntryName(""); setValue(""); }}>取消编辑</Button>}
      </div>
    </form>
  </section>;
}
export default CollectionDetails;
