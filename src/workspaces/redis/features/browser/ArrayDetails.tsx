import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import Toast from "../../components/Toast";
import { useEffect, useRef, useState } from "react";
import { useConfirmDialog } from "../../components/useConfirmDialog";

import {
  aggregateArray,
  appendArrayElements,
  deleteArrayElements,
  deleteArrayRange,
  getArrayRange,
  getArraySummary,
  searchArray,
  setArrayElement,
} from "../../lib/tauri";
import type {
  ArrayAggregateOperation,
  ArraySummary,
} from "../../lib/types";
import { browserErrorMessage } from "./browserState";
import {
  applyArrayAggregate,
  applyArrayRange,
  applyArraySearch,
  createArrayDetailState,
  isCurrentArrayRequest,
  type ArrayDetailState,
  type ArrayRequestToken,
} from "./arrayState";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import { OptionSelect } from "@/components/ui/option-select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { actionTableClass, boxedTableWrapClass, cardClass, cardHeadingClass, codeBlockClass, emptyTextClass, eyebrowClass, panelHeadingClass, statusNoticeClass, tableClass, tagClass, valueCodeClass } from "../../components/classNames";

interface ArrayDetailsProps {
  connectionId: string;
  keyName: string;
  initialSummary?: ArraySummary;
  disabled?: boolean;
  onBusyChange?: (busy: boolean) => void;
}

type ArrayTab = "view" | "search" | "aggregate";
type SearchCriteria = "EXACT" | "GLOB" | "PREFIX" | "SUFFIX";

const ARRAY_PAGE_SIZE = 500;

function isIndex(value: string): boolean {
  return /^\d{1,20}$/.test(value.trim());
}

function formatJson(value: unknown): string {
  return JSON.stringify(value, null, 2) ?? "null";
}

function errorMessage(error: unknown, fallback: string): string {
  return browserErrorMessage(error, fallback);
}

function ArraySummaryCards({ summary }: { summary: ArraySummary | null }) {
  const cards = [
    ["长度", summary?.length ?? "—"],
    ["已占用槽位", summary?.count ?? "—"],
    ["下一个索引", summary?.next_index ?? "—"],
  ];
  return (
    <div className="grid grid-cols-3 gap-2" aria-label="Array 摘要">
      {cards.map(([label, value]) => (
        <div className="grid min-w-0 gap-1 rounded-sm border border-border bg-surface-subtle p-2.5 [&>span]:text-[11px] [&>span]:text-muted-foreground [&>strong]:truncate [&>strong]:font-mono [&>strong]:text-xs [&>strong]:font-medium" key={label}>
          <span>{label}</span>
          <strong>{value}</strong>
        </div>
      ))}
    </div>
  );
}

export function ArrayDetails({
  connectionId,
  keyName,
  initialSummary,
  disabled = false,
  onBusyChange,
}: ArrayDetailsProps) {
  const [state, setState] = useState<ArrayDetailState>(() =>
    createArrayDetailState(initialSummary ?? null),
  );
  const [busy, setBusy] = useState(false);
  const [editingIndex, setEditingIndex] = useState<string | null>(null);
  const [editingValue, setEditingValue] = useState("");
  const [writeIndex, setWriteIndex] = useState("");
  const [writeValue, setWriteValue] = useState("");
  const [appendText, setAppendText] = useState("");
  const [searchCriteria, setSearchCriteria] = useState<SearchCriteria>("EXACT");
  const [searchValue, setSearchValue] = useState("");
  const [searchStart, setSearchStart] = useState("");
  const [searchEnd, setSearchEnd] = useState("");
  const [searchNoCase, setSearchNoCase] = useState(false);
  const [searchWithValues, setSearchWithValues] = useState(true);
  const [searchLimit, setSearchLimit] = useState("100");
  const [aggregateOperation, setAggregateOperation] =
    useState<ArrayAggregateOperation>("SUM");
  const [aggregateStart, setAggregateStart] = useState("");
  const [aggregateEnd, setAggregateEnd] = useState("");
  const [aggregateMatch, setAggregateMatch] = useState("");
  const [aggregateLimit, setAggregateLimit] = useState("100");
  const { confirm, confirmationDialog } = useConfirmDialog(JSON.stringify([
    connectionId, keyName, disabled, busy, state.activeTab, state.rangeStart, state.rangeEnd,
    editingIndex, editingValue,
  ]));
  const confirmationRef = useRef(confirm);
  confirmationRef.current = confirm;
  const inFlight = useRef(false);
  const requestRef = useRef<ArrayRequestToken | null>(null);
  const requestIdRef = useRef(0);

  const beginRequest = (tab: ArrayTab = state.activeTab): ArrayRequestToken => {
    const token: ArrayRequestToken = {
      connectionId,
      key: keyName,
      requestId: requestIdRef.current + 1,
    };
    requestIdRef.current = token.requestId;
    requestRef.current = token;
    inFlight.current = true;
    setBusy(true);
    setState((current) => ({ ...current, activeTab: tab, loading: true, error: null }));
    return token;
  };

  const isCurrent = (token: ArrayRequestToken) =>
    isCurrentArrayRequest(requestRef.current, token);

  const finishRequest = (token: ArrayRequestToken) => {
    if (isCurrent(token)) {
      inFlight.current = false;
      setBusy(false);
      setState((current) => ({ ...current, loading: false }));
    }
  };

  const loadViewData = async (
    token: ArrayRequestToken,
    start: string,
    end: string,
  ) => {
    const [summary, range] = await Promise.all([
      getArraySummary({ connection_id: token.connectionId, key: token.key }),
      getArrayRange({
        connection_id: token.connectionId,
        key: token.key,
        start,
        end,
      }),
    ]);
    if (!isCurrent(token)) {
      return;
    }
    setState((current) => applyArrayRange({ ...current, summary }, range));
  };

  const runRange = async (start = state.rangeStart, end = state.rangeEnd) => {
    const normalizedStart = start.trim();
    const normalizedEnd = end.trim();
    if (!isIndex(normalizedStart) || !isIndex(normalizedEnd)) {
      setState((current) => ({
        ...current,
        error: "范围索引必须是 0 到 20 位的非负整数。",
      }));
      return;
    }
    setState((current) => ({
      ...current,
      rangeStart: normalizedStart,
      rangeEnd: normalizedEnd,
    }));
    const token = beginRequest("view");
    try {
      await loadViewData(token, normalizedStart, normalizedEnd);
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: errorMessage(caught, "读取 Array 范围失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  useEffect(() => {
    setState(createArrayDetailState(initialSummary ?? null));
    const token: ArrayRequestToken = {
      connectionId,
      key: keyName,
      requestId: requestIdRef.current + 1,
    };
    requestIdRef.current = token.requestId;
    requestRef.current = token;
    inFlight.current = true;
    setBusy(true);
    setState((current) => ({ ...current, loading: true }));
    void loadViewData(token, "0", "499")
      .catch((caught) => {
        if (isCurrent(token)) {
          setState((current) => ({
            ...current,
            loading: false,
            error: errorMessage(caught, "读取 Array 失败，请稍后重试。"),
          }));
        }
      })
      .finally(() => finishRequest(token));
    return () => {
      requestIdRef.current += 1;
      requestRef.current = null;
      inFlight.current = false;
    };
    // The initial summary is a seed only. A key/connection change starts a new request.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectionId, keyName]);

  useEffect(() => {
    onBusyChange?.(busy);
  }, [busy, onBusyChange]);

  const runMutation = async (operation: () => Promise<unknown>) => {
    if (busy || disabled || inFlight.current) return;
    const token = beginRequest("view");
    try {
      await operation();
      if (!isCurrent(token)) return;
      await loadViewData(token, state.rangeStart, state.rangeEnd);
      if (isCurrent(token)) {
        setEditingIndex(null);
        setWriteIndex("");
        setWriteValue("");
        setAppendText("");
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: errorMessage(caught, "修改 Array 失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleWrite = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const index = writeIndex.trim();
    if (!isIndex(index) || writeValue.length === 0) {
      setState((current) => ({ ...current, error: "索引必须为非负整数，值不能为空。" }));
      return;
    }
    await runMutation(() =>
      setArrayElement({
        connection_id: connectionId,
        key: keyName,
        index,
        value: writeValue,
      }),
    );
  };

  const handleAppend = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const values = appendText.split("\n").map((value) => value.trim()).filter(Boolean);
    if (values.length === 0) {
      setState((current) => ({ ...current, error: "至少填写一个要追加的值。" }));
      return;
    }
    await runMutation(() =>
      appendArrayElements({ connection_id: connectionId, key: keyName, values }),
    );
  };

  const handleSaveCell = async (index: string) => {
    if (editingValue.length === 0) {
      setState((current) => ({ ...current, error: "值不能为空；删除槽位请使用删除操作。" }));
      return;
    }
    await runMutation(() =>
      setArrayElement({
        connection_id: connectionId,
        key: keyName,
        index,
        value: editingValue,
      }),
    );
  };

  const handleDeleteCell = async (index: string) => {
    if (busy || disabled || inFlight.current) return;
    const previousRequest = requestRef.current;
    const accepted = await confirm(`确定删除 Array 索引“${index}”吗？`);
    if (!accepted || confirmationRef.current !== confirm || !previousRequest || !isCurrent(previousRequest) || inFlight.current) return;
    await runMutation(() =>
      deleteArrayElements({ connection_id: connectionId, key: keyName, indices: [index] }),
    );
  };

  const handleDeleteRange = async () => {
    if (busy || disabled || inFlight.current) return;
    const previousRequest = requestRef.current;
    const accepted = await confirm(`确定删除索引 ${state.rangeStart} 到 ${state.rangeEnd} 吗？`);
    if (!accepted || confirmationRef.current !== confirm || !previousRequest || !isCurrent(previousRequest) || inFlight.current) return;
    await runMutation(() =>
      deleteArrayRange({
        connection_id: connectionId,
        key: keyName,
        start: state.rangeStart,
        end: state.rangeEnd,
      }),
    );
  };

  const handleSearch = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const value = searchValue.trim();
    const limit = Number(searchLimit);
    if (value === "" || !Number.isInteger(limit) || limit < 1 || limit > ARRAY_PAGE_SIZE) {
      setState((current) => ({
        ...current,
        error: "搜索值不能为空，返回数量必须是 1 到 500。",
      }));
      return;
    }
    const token = beginRequest("search");
    try {
      const result = await searchArray({
        connection_id: connectionId,
        key: keyName,
        start: searchStart.trim() || null,
        end: searchEnd.trim() || null,
        predicates: [{ criteria: searchCriteria, value }],
        combinator: null,
        nocase: searchNoCase,
        with_values: searchWithValues,
        limit,
      });
      if (isCurrent(token)) {
        setState((current) => applyArraySearch(current, result));
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: errorMessage(caught, "搜索 Array 失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const handleAggregate = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (aggregateOperation === "MATCH" && aggregateMatch.trim() === "") {
      setState((current) => ({ ...current, error: "MATCH 操作需要填写匹配值。" }));
      return;
    }
    const limit = Number(aggregateLimit);
    if (!Number.isInteger(limit) || limit < 1 || limit > ARRAY_PAGE_SIZE) {
      setState((current) => ({ ...current, error: "聚合范围上限必须是 1 到 500。" }));
      return;
    }
    const token = beginRequest("aggregate");
    try {
      const result = await aggregateArray({
        connection_id: connectionId,
        key: keyName,
        operation: aggregateOperation,
        start: aggregateStart.trim() || null,
        end: aggregateEnd.trim() || null,
        values: aggregateOperation === "MATCH" ? [aggregateMatch] : [],
        limit,
      });
      if (isCurrent(token)) {
        setState((current) => applyArrayAggregate(current, result));
      }
    } catch (caught) {
      if (isCurrent(token)) {
        setState((current) => ({
          ...current,
          loading: false,
          error: errorMessage(caught, "聚合 Array 失败，请稍后重试。"),
        }));
      }
    } finally {
      finishRequest(token);
    }
  };

  const displayState = state.loading && state.cells.length === 0 ? "正在读取 Array…" : null;

  return (
    <section className="grid gap-3.5" aria-labelledby="array-details-title" aria-busy={busy || disabled}>
      {confirmationDialog}
      <div className={cn(panelHeadingClass, "items-center flex-wrap")}>
        <div>
          <p className={eyebrowClass}>REDIS MODULE</p>
          <h3 id="array-details-title">Array</h3>
        </div>
        <span className={tagClass}>AR*</span>
      </div>
      <ArraySummaryCards summary={state.summary} />
      <Tabs value={state.activeTab} onValueChange={(value) => setState((current) => ({ ...current, activeTab: value as typeof current.activeTab }))} className="contents">
      <TabsList className="justify-self-start" aria-label="Array 视图">
        <TabsTrigger value="view" disabled={busy || disabled} className="text-xs">浏览</TabsTrigger>
        <TabsTrigger value="search" disabled={busy || disabled} className="text-xs">搜索</TabsTrigger>
        <TabsTrigger value="aggregate" disabled={busy || disabled} className="text-xs">聚合</TabsTrigger>
      </TabsList>

      {state.error ? <Toast kind="error" message={state.error} onClose={() => setState((current) => ({ ...current, error: null }))} resetKey={state} /> : null}
      {displayState ? <p role="status" className={statusNoticeClass}>{displayState}</p> : null}

      <TabsContent value="view" className="mt-0 grid min-w-0 gap-3">
          <form className="grid grid-cols-[minmax(100px,0.7fr)_minmax(100px,0.7fr)_auto_auto] items-end gap-2.5" onSubmit={(event) => { event.preventDefault(); void runRange(); }}>
            <FormField label="起始索引">
              {(control) => (
                <Input {...control} size="compact" value={state.rangeStart} onChange={(event) => setState((current) => ({ ...current, rangeStart: event.target.value }))} disabled={busy || disabled} inputMode="numeric" />
              )}
            </FormField>
            <FormField label="结束索引">
              {(control) => (
                <Input {...control} size="compact" value={state.rangeEnd} onChange={(event) => setState((current) => ({ ...current, rangeEnd: event.target.value }))} disabled={busy || disabled} inputMode="numeric" />
              )}
            </FormField>
            <Button size="compact" type="submit" disabled={busy || disabled}>读取范围</Button>
            <Button variant="destructive-outline" size="compact" onClick={() => void handleDeleteRange()} disabled={busy || disabled}>删除范围</Button>
          </form>

          <div className="grid grid-cols-2 gap-2.5">
            <form className={cn(cardClass, "content-start [&>button]:justify-self-start")} onSubmit={(event) => void handleWrite(event)}>
              <div className={cardHeadingClass}><h4>写入元素</h4><span>ARSET</span></div>
              <div className="grid grid-cols-2 gap-2.5">
                <FormField label="索引">{(control) => <Input {...control} size="compact" value={writeIndex} onChange={(event) => setWriteIndex(event.target.value)} disabled={busy || disabled} inputMode="numeric" />}</FormField>
                <FormField label="值">{(control) => <Input {...control} size="compact" value={writeValue} onChange={(event) => setWriteValue(event.target.value)} disabled={busy || disabled} />}</FormField>
              </div>
              <Button variant="outline" size="compact" type="submit" disabled={busy || disabled}>写入</Button>
            </form>
            <form className={cn(cardClass, "content-start [&>button]:justify-self-start")} onSubmit={(event) => void handleAppend(event)}>
              <div className={cardHeadingClass}><h4>追加元素</h4><span>ARSET</span></div>
              <FormField label="每行一个值">{(control) => <Textarea {...control} size="compact" value={appendText} onChange={(event) => setAppendText(event.target.value)} disabled={busy || disabled} rows={2} />}</FormField>
              <Button variant="outline" size="compact" type="submit" disabled={busy || disabled}>追加</Button>
            </form>
          </div>

          {state.cells.length > 0 ? (
            <div className={boxedTableWrapClass}>
              <table className={cn(actionTableClass, "min-w-[520px]")}>
                <caption>Array 索引 {state.rangeStart} 至 {state.rangeEnd}</caption>
                <thead><tr><th scope="col">索引</th><th scope="col">值</th><th scope="col">操作</th></tr></thead>
                <tbody>
                  {state.cells.map((cell) => {
                    const editing = editingIndex === cell.index;
                    return (
                      <tr key={cell.index}>
                        <td><code>{cell.index}</code></td>
                        <td>
                          {editing ? (
                            <Input size="compact" aria-label={`编辑索引 ${cell.index}`} value={editingValue} onChange={(event) => setEditingValue(event.target.value)} disabled={busy || disabled} />
                          ) : cell.value === null ? (
                            <span className="italic text-muted-foreground">空槽位</span>
                          ) : (
                            <code className={valueCodeClass} title={cell.value}>{cell.value}</code>
                          )}
                        </td>
                        <td>
                          {cell.value !== null ? (
                            <div className="flex gap-1.5">
                              {editing ? (
                                <>
                                  <Button variant="ghost" size="compact" onClick={() => void handleSaveCell(cell.index)} disabled={busy || disabled}>保存</Button>
                                  <Button variant="ghost" size="compact" onClick={() => setEditingIndex(null)} disabled={busy || disabled}>取消</Button>
                                </>
                              ) : (
                                <Button variant="ghost" size="compact" onClick={() => { setEditingIndex(cell.index); setEditingValue(cell.value ?? ""); }} disabled={busy || disabled}>编辑</Button>
                              )}
                              <Button variant="destructive-outline" size="compact" onClick={() => void handleDeleteCell(cell.index)} disabled={busy || disabled}>删除</Button>
                            </div>
                          ) : <span className="text-muted-foreground">不可操作</span>}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          ) : !state.loading ? <p className={emptyTextClass}>当前范围没有元素。</p> : null}
      </TabsContent>

      <TabsContent value="search" className="mt-0 grid min-w-0 gap-3">
          <form className={cn(cardClass, "items-end")} onSubmit={(event) => void handleSearch(event)}>
            <div className="grid gap-2.5 grid-cols-3">
              <FormField label="匹配方式">{(control) => <OptionSelect {...control} value={searchCriteria} disabled={busy || disabled} onChange={(value) => setSearchCriteria(value as SearchCriteria)} options={[{ value: "EXACT", label: "精确" }, { value: "GLOB", label: "Glob" }, { value: "PREFIX", label: "前缀" }, { value: "SUFFIX", label: "后缀" }]} />}</FormField>
              <FormField label="匹配值">{(control) => <Input {...control} size="compact" value={searchValue} onChange={(event) => setSearchValue(event.target.value)} disabled={busy || disabled} />}</FormField>
              <FormField label="返回数量">{(control) => <Input {...control} size="compact" type="number" min="1" max={ARRAY_PAGE_SIZE} value={searchLimit} onChange={(event) => setSearchLimit(event.target.value)} disabled={busy || disabled} />}</FormField>
            </div>
            <div className="grid grid-cols-2 gap-2.5">
              <FormField label="起始索引（可选）">{(control) => <Input {...control} size="compact" value={searchStart} onChange={(event) => setSearchStart(event.target.value)} disabled={busy || disabled} />}</FormField>
              <FormField label="结束索引（可选）">{(control) => <Input {...control} size="compact" value={searchEnd} onChange={(event) => setSearchEnd(event.target.value)} disabled={busy || disabled} />}</FormField>
            </div>
            <div className="flex flex-wrap items-center gap-2.5 text-xs text-muted-foreground">
              <Checkbox checked={searchWithValues} onChange={(event) => setSearchWithValues(event.target.checked)} disabled={busy || disabled} className="text-xs">返回值</Checkbox>
              <Checkbox checked={searchNoCase} onChange={(event) => setSearchNoCase(event.target.checked)} disabled={busy || disabled} className="text-xs">忽略大小写</Checkbox>
              <Button size="compact" type="submit" disabled={busy || disabled}>执行搜索</Button>
            </div>
          </form>
          {state.search ? (
            <div className={boxedTableWrapClass}>
              <table className={cn(tableClass, "min-w-[520px]")}><caption>搜索结果：{state.search.total} 项</caption><thead><tr><th scope="col">索引</th><th scope="col">值</th></tr></thead><tbody>{state.search.elements.map((element) => <tr key={element.index}><td><code>{element.index}</code></td><td><code className={valueCodeClass}>{searchWithValues ? element.value || "空值" : "未读取"}</code></td></tr>)}</tbody></table>
            </div>
          ) : <p className={emptyTextClass}>输入条件后搜索 Array 元素。</p>}
      </TabsContent>

      <TabsContent value="aggregate" className="mt-0 grid min-w-0 gap-3">
          <form className={cn(cardClass, "items-end")} onSubmit={(event) => void handleAggregate(event)}>
            <div className="grid gap-2.5 grid-cols-3">
              <FormField label="聚合操作">{(control) => <OptionSelect {...control} value={aggregateOperation} disabled={busy || disabled} onChange={(value) => setAggregateOperation(value as ArrayAggregateOperation)} options={[{ value: "SUM", label: "SUM" }, { value: "MIN", label: "MIN" }, { value: "MAX", label: "MAX" }, { value: "AND", label: "AND" }, { value: "OR", label: "OR" }, { value: "XOR", label: "XOR" }, { value: "MATCH", label: "MATCH" }, { value: "USED", label: "USED" }]} />}</FormField>
              <FormField label="上限">{(control) => <Input {...control} size="compact" type="number" min="1" max={ARRAY_PAGE_SIZE} value={aggregateLimit} onChange={(event) => setAggregateLimit(event.target.value)} disabled={busy || disabled} />}</FormField>
              {aggregateOperation === "MATCH" ? <FormField label="匹配值">{(control) => <Input {...control} size="compact" value={aggregateMatch} onChange={(event) => setAggregateMatch(event.target.value)} disabled={busy || disabled} />}</FormField> : null}
            </div>
            <div className="grid grid-cols-2 gap-2.5">
              <FormField label="起始索引（可选）">{(control) => <Input {...control} size="compact" value={aggregateStart} onChange={(event) => setAggregateStart(event.target.value)} disabled={busy || disabled} />}</FormField>
              <FormField label="结束索引（可选）">{(control) => <Input {...control} size="compact" value={aggregateEnd} onChange={(event) => setAggregateEnd(event.target.value)} disabled={busy || disabled} />}</FormField>
            </div>
            <Button size="compact" type="submit" disabled={busy || disabled}>执行聚合</Button>
          </form>
          {state.aggregate ? <pre className={cn(codeBlockClass, "max-h-[280px]")} aria-label="Array 聚合结果">{formatJson(state.aggregate)}</pre> : <p className={emptyTextClass}>选择操作后查看聚合结果。</p>}
      </TabsContent>
      </Tabs>
    </section>
  );
}

export default ArrayDetails;
